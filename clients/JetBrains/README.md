# TwinFork for JetBrains IDEs

Use an IntelliJ Platform IDE based on build 243 or later, such as IntelliJ IDEA, PyCharm or WebStorm. Install the [TwinFork CLI](https://uniqueoss.com/twinfork) on the same Linux or macOS machine as the project.

1. Download [TwinForkJetBrains.zip](https://github.com/uniqueopensource/TwinFork/releases/download/v0.1.0/TwinForkJetBrains.zip). In **Settings → Plugins**, choose **Install Plugin from Disk** and select the ZIP.
2. Prepare a disposable shop with `twinfork init` and `twinfork up --offline` in a trusted test folder, then open that folder as a project.
3. Choose **Tools → TwinFork** and **List forks**. Select the installed `twinfork` executable once. The path is saved in this IDE profile.
4. Create a fork named `cart`, verify it and compare it with `base`. Choose **Replay a recording** to open a saved `.twin` bundle.

The plugin runs the CLI in the background with a two minute timeout. It distinguishes findings from execution errors. Canceling a command stops its local process. Use **Choose the TwinFork executable** to change the path.
