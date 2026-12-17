package com.uniqueoss.twinfork;

import java.nio.file.Path;
import java.util.List;
import com.uniqueoss.twinfork.TwinForkProcess.Operation;

public class JetBrains {
    static Path binary, project;
    static void run(List<String> args, int expected) throws Exception {
        var r = TwinForkProcess.execute(binary, project, args, () -> false);
        if (r.exit() != expected) throw new AssertionError(args + " " + r.output());
        System.out.println(args.getFirst() + " " + r.title());
    }
    public static void main(String[] argv) throws Exception {
        binary = Path.of(argv[0]).toAbsolutePath();
        project = Path.of(argv[1]).toAbsolutePath();
        run(List.of("init"), 0);
        run(List.of("up", "--offline"), 0);
        run(TwinForkProcess.arguments(Operation.LIST, ""), 0);
        run(TwinForkProcess.arguments(Operation.CREATE, "cart"), 0);
        run(TwinForkProcess.arguments(Operation.VERIFY, "cart"), 0);
        run(TwinForkProcess.arguments(Operation.COMPARE, "cart"), 0);
        run(List.of("inject", "cart", "--fail-http", "api.stripe.com:502"), 0);
        run(TwinForkProcess.arguments(Operation.COMPARE, "cart"), 1);
        run(TwinForkProcess.arguments(Operation.REPLAY,
            project.resolve(".twinfork/bundles/cart.twin").toString()), 0);
        for (String name : List.of("", "-C", "../cart", "bad name", "a".repeat(65))) {
            try {
                TwinForkProcess.arguments(Operation.VERIFY, name);
                throw new AssertionError("Invalid name accepted");
            } catch (IllegalArgumentException expected) { }
        }
    }
}
