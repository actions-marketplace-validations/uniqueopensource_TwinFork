<img src="media/icon.png" width="96" alt="TwinFork">

# TwinFork for VS Code

Open a trusted Linux, WSL or macOS project and select **TwinFork → Start base**. Use the fork button to snapshot an edited workspace. Compare with its parent or verify a branch. Select a saved replay to inspect events and use **Debug replay** to step forward or backward.

The extension uses the first workspace folder. Set the machine setting `twinfork.binary` to the absolute path of the CLI if it is outside PATH. The bundled platform CLI takes precedence over PATH when present.

The viewer compares recorded events by index. File and line hints come from the fixture. Reverse stepping inspects recorded data, without manipulating a running process. Use synthetic fixtures only. See the monorepo README for integration limits.


## VS Code Web

Generate a review in the project root with `twinfork review --json > twinfork.review.json`. Open that folder in VS Code Web to inspect recorded changes, findings and debug steps. The export is read-only. Publish only reviewed synthetic data.
