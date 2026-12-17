package com.uniqueoss.twinfork;

import com.intellij.ide.impl.TrustedProjects;
import com.intellij.ide.util.PropertiesComponent;
import com.intellij.openapi.actionSystem.ActionUpdateThread;
import com.intellij.openapi.actionSystem.AnActionEvent;
import com.intellij.openapi.progress.ProgressIndicator;
import com.intellij.openapi.progress.Task;
import com.intellij.openapi.project.DumbAwareAction;
import com.intellij.openapi.project.Project;
import com.intellij.openapi.ui.Messages;
import com.intellij.openapi.wm.WindowManager;
import java.awt.Component;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import javax.swing.*;
import javax.swing.filechooser.FileNameExtensionFilter;
import org.jetbrains.annotations.NotNull;
import com.uniqueoss.twinfork.TwinForkProcess.Operation;

public final class TwinForkAction extends DumbAwareAction {
    private static final String KEY = "com.uniqueoss.twinfork.executable";
    @Override public @NotNull ActionUpdateThread getActionUpdateThread() { return ActionUpdateThread.BGT; }
    @Override public void update(@NotNull AnActionEvent event) {
        event.getPresentation().setEnabledAndVisible(event.getProject() != null);
    }

    @Override public void actionPerformed(@NotNull AnActionEvent event) {
        Project project = event.getProject();
        if (project == null || project.getBasePath() == null) return;
        if (!TrustedProjects.isTrusted(project)) {
            Messages.showErrorDialog(project, "Open a trusted local project first.", "TwinFork");
            return;
        }
        Component window = WindowManager.getInstance().getFrame(project);
        Path root = Path.of(project.getBasePath());
        Operation action = (Operation) JOptionPane.showInputDialog(window, "Choose an operation", "TwinFork",
                JOptionPane.PLAIN_MESSAGE, null, Operation.values(), Operation.LIST);
        if (action == null) return;
        PropertiesComponent settings = PropertiesComponent.getInstance();
        String binary = settings.getValue(KEY);
        if (binary == null || action == Operation.CONFIGURE) {
            JFileChooser chooser = new JFileChooser(System.getProperty("user.home"));
            chooser.setDialogTitle("Choose your installed TwinFork CLI");
            if (chooser.showOpenDialog(window) != JFileChooser.APPROVE_OPTION) return;
            Path file = chooser.getSelectedFile().toPath().toAbsolutePath();
            if (!Files.isRegularFile(file) || !Files.isExecutable(file)) {
                Messages.showErrorDialog(project, "Select an executable file.", "TwinFork");
                return;
            }
            binary = file.toString();
            settings.setValue(KEY, binary);
            if (action == Operation.CONFIGURE) return;
        }
        String name = "";
        if (action == Operation.REPLAY) {
            JFileChooser chooser = new JFileChooser(root.resolve(".twinfork/bundles").toFile());
            chooser.setFileFilter(new FileNameExtensionFilter("TwinFork recordings", "twin"));
            if (chooser.showOpenDialog(window) != JFileChooser.APPROVE_OPTION) return;
            name = chooser.getSelectedFile().getAbsolutePath();
        } else if (action != Operation.LIST) {
            name = Messages.showInputDialog(project, "Fork name", action.toString(), null,
                    action == Operation.VERIFY ? "base" : "cart", null);
            if (name == null) return;
        }
        List<String> args;
        try { args = TwinForkProcess.arguments(action, name); }
        catch (IllegalArgumentException e) { Messages.showErrorDialog(project, e.getMessage(), "TwinFork"); return; }
        Path cli = Path.of(binary);
        new Task.Backgroundable(project, "TwinFork · " + action, true) {
            private TwinForkProcess.Result result;
            @Override public void run(@NotNull ProgressIndicator progress) {
                try { result = TwinForkProcess.execute(cli, root, args, () -> progress.isCanceled() || project.isDisposed()); }
                catch (InterruptedException ex) { Thread.currentThread().interrupt(); }
                catch (java.io.IOException ex) { result = new TwinForkProcess.Result(2, ex.getMessage()); }
            }
            @Override public void onSuccess() {
                if (result == null || project.isDisposed()) return;
                JTextArea text = new JTextArea(result.output(), 19, 78);
                text.setEditable(false);
                text.setCaretPosition(0);
                text.setLineWrap(true);
                text.setWrapStyleWord(true);
                JOptionPane.showMessageDialog(window, new JScrollPane(text),
                        "TwinFork · " + result.title(), JOptionPane.PLAIN_MESSAGE);
            }
        }.queue();
    }
}
