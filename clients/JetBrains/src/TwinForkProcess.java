package com.uniqueoss.twinfork;

import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;

final class TwinForkProcess {
    record Result(int exit, String output) {
        String title() {
            return switch (exit) {
                case 0 -> "Completed";
                case 1 -> "Findings";
                default -> "Error " + exit;
            };
        }
    }

    enum Operation {
        LIST("List forks"), VERIFY("Verify a fork"), COMPARE("Compare with base"),
        CREATE("Create a fork"), REPLAY("Replay a recording"), CONFIGURE("Choose the TwinFork executable");

        private final String label;
        Operation(String label) { this.label = label; }
        @Override public String toString() { return label; }
    }

    static List<String> arguments(Operation action, String name) {
        if (action == Operation.LIST) return List.of("ls");
        if (action == Operation.REPLAY) {
            Path file = Path.of(name);
            if (!file.isAbsolute() || !name.endsWith(".twin") || !Files.isRegularFile(file))
                throw new IllegalArgumentException("Choose an existing .twin file.");
            return List.of("replay", name);
        }
        if (!name.matches("[A-Za-z0-9_][A-Za-z0-9_-]{0,63}"))
            throw new IllegalArgumentException("Enter a fork name containing up to 64 letters, numbers, underscores or dashes.");
        return switch (action) {
            case VERIFY -> List.of("verify", name);
            case COMPARE -> List.of("diff", "base", name);
            case CREATE -> List.of("fork", name, "--offline");
            default -> throw new IllegalArgumentException("Select a command.");
        };
    }

    static Result execute(Path cli, Path directory, List<String> args, BooleanSupplier canceled)
            throws IOException, InterruptedException {
        if (!cli.isAbsolute() || !Files.isRegularFile(cli) || !Files.isExecutable(cli))
            throw new IOException("Choose the installed TwinFork executable in Tools → TwinFork.");
        List<String> command = new ArrayList<>(List.of(cli.toString(), "-C", directory.toString()));
        command.addAll(args);
        ProcessBuilder builder = new ProcessBuilder(command).directory(directory.toFile()).redirectErrorStream(true);
        builder.environment().keySet().retainAll(List.of("HOME", "PATH", "LANG", "TMPDIR", "LC_ALL", "USER"));
        Process child = builder.start();
        AtomicReference<IOException> error = new AtomicReference<>();
        StringBuilder output = new StringBuilder();
        Thread reader = Thread.ofPlatform().daemon().name("TwinFork output").start(() -> {
            try (InputStream in = child.getInputStream()) {
                byte[] first = in.readNBytes(262144);
                output.append(new String(first, StandardCharsets.UTF_8));
                if (in.read() != -1) {
                    output.append("\nOutput truncated after 256 KiB.");
                    in.transferTo(java.io.OutputStream.nullOutputStream());
                }
            } catch (IOException ex) { error.set(ex); }
        });
        try {
            child.getOutputStream().close();
            long deadline = System.nanoTime() + TimeUnit.MINUTES.toNanos(2);
            while (!child.waitFor(150, TimeUnit.MILLISECONDS)) {
                if (canceled.getAsBoolean()) throw new IOException("Canceled.");
                if (System.nanoTime() > deadline) throw new IOException("TwinFork timed out after two minutes.");
            }
            reader.join(3000);
            if (reader.isAlive()) throw new IOException("The output stream did not close.");
            if (error.get() != null) throw error.get();
            return new Result(child.exitValue(), output.toString());
        } finally {
            if (child.isAlive()) {
                child.descendants().forEach(ProcessHandle::destroyForcibly);
                child.destroyForcibly();
            }
            child.getInputStream().close();
        }
    }
}
