// The emulator translates guest wall time via libc but uses a direct system
// call for getrandom. Service only those requests from our own thread group.
// No attaching, tracing another process, or writing via process_vm_writev.
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <stddef.h>
#include <pthread.h>
#include <sys/ioctl.h>
#include <sys/prctl.h>
#include <string.h>
#include <fcntl.h>
static int channel[2];
static void *entropy_listener(void *ignored) {
    (void)ignored;
    int fd;
    if (read(channel[0], &fd, sizeof(fd)) != sizeof(fd)) _exit(125);
    // Going through the kernel for this bounded copy turns an unmapped
    // buffer into EFAULT, instead of a SIGSEGV inside the emulator.
    for (;;) {
        struct seccomp_notif n = {0};
        if (ioctl(fd, SECCOMP_IOCTL_NOTIF_RECV, &n) < 0) {
            if (errno == EINTR || errno == ENOENT) continue;
            _exit(125);
        }
        struct seccomp_notif_resp result = {.id=n.id, .error=-EPERM};
        if (n.data.nr == SYS_getrandom && syscall(SYS_tgkill,getpid(),n.pid,0)==0 &&
            ioctl(fd, SECCOMP_IOCTL_NOTIF_ID_VALID, &n.id)==0) {
            unsigned char data[4096];
            size_t size = n.data.args[1] > sizeof(data) ? sizeof(data) : (size_t)n.data.args[1];
            result.error = 0;
            if ((unsigned)n.data.args[2] & ~7U) result.error = -EINVAL;
            else if (size) {
                fixture_bytes(data,size);
                int pair[2];
                if (pipe2(pair,O_CLOEXEC|O_NONBLOCK)) result.error = -errno;
                else {
                    if (write(pair[1],data,size)!=(ssize_t)size) result.error = -EIO;
                    else if (ioctl(fd, SECCOMP_IOCTL_NOTIF_ID_VALID,&n.id)) result.error=-EINTR;
                    else {
                        ssize_t copied = read(pair[0],(void *)(uintptr_t)n.data.args[0],size);
                        if (copied<0) result.error=-errno;
                        else result.val=copied;
                    }
                    close(pair[0]); close(pair[1]);
                }
            }
        }
        if (ioctl(fd,SECCOMP_IOCTL_NOTIF_SEND,&result)<0 && errno!=ENOENT) _exit(125);
    }
}
static void fail_entropy(void) {
    static const char msg[]="TwinFork requires seccomp user notification for static test binaries\n";
    write(2,msg,sizeof(msg)-1); _exit(125);
}
__attribute__((constructor)) static void static_runner(void) {
    const char *mode=getenv("TWINFORK_STATIC");
    if (!mode || strcmp(mode,"1")) return;
    struct sock_filter instructions[]={
        BPF_STMT(BPF_LD | BPF_W | BPF_ABS,offsetof(struct seccomp_data,nr)),
        BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K,SYS_getrandom,0,1),
        BPF_STMT(BPF_RET | BPF_K,SECCOMP_RET_USER_NOTIF),
        BPF_STMT(BPF_RET | BPF_K,SECCOMP_RET_ALLOW)
    };
    struct sock_fprog p={.len=sizeof(instructions)/sizeof(instructions[0]),.filter=instructions};
    pthread_t worker;
    if (prctl(PR_SET_NO_NEW_PRIVS,1,0,0,0) || pipe2(channel,O_CLOEXEC) ||
        pthread_create(&worker,NULL,entropy_listener,NULL) || pthread_detach(worker)) fail_entropy();
    int fd=syscall(SYS_seccomp,SECCOMP_SET_MODE_FILTER,SECCOMP_FILTER_FLAG_NEW_LISTENER,&p);
    if (fd<0 || write(channel[1],&fd,sizeof(fd))!=sizeof(fd)) fail_entropy();
}
