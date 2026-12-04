# FPK Launcher

A Minecraft Java Edition launcher prototype built with Rust, targeting **Minecraft Java 26.3**.

## Current prototype
- Fetches Mojang's official version manifest.
- Lists release and snapshot versions.
- Downloads version metadata and the vanilla client JAR.
- Checks the downloaded JAR size and SHA-1 against Mojang's metadata before saving it.
- Downloads and verifies the asset index and asset objects.
- Installs library artifacts and Linux native classifiers declared in the version metadata.
- Safely extracts Linux native libraries into the version's native directory.
- Adds an initial Java process launcher using Mojang's JVM/game arguments and an offline profile.
- Revalidates cached assets and libraries before reusing them.
- Defaults the install command to Minecraft Java 26.3.
- Saves the selected Minecraft version, offline username, instance name, memory allocation, and optional Java executable path in `config.json`.
- Checks the Java runtime version against the version requirement in Mojang metadata before launching.
- Supports selecting a specific Java executable in GUI Settings; an empty path uses `JAVA_HOME` or `PATH`.
- Uses the platform data directory; set `FPK_HOME` to override it.\n- Provides an Instances page to create instance folders and switch the active instance from the GUI.

## Build
```sh
cargo build --release
cargo build --release -p fpk-gui
```

Run the desktop GUI with:
```sh
cargo run --release -p fpk-gui
```

The GUI currently provides version selection, install/repair, an instance manager for creating and switching isolated game folders, and an offline-profile Play action. Preferences are saved automatically to `config.json` in the launcher data directory. In Settings, set **Java executable path** to a full path such as `/usr/lib/jvm/java-21-openjdk/bin/java`; leave it blank to use `JAVA_HOME` or Java from `PATH`. The launcher checks that the selected runtime meets the Minecraft version's minimum Java major version.

## CLI
```sh
cargo run -p fpk-cli -- home
cargo run -p fpk-cli -- list release
cargo run -p fpk-cli -- list snapshot
cargo run -p fpk-cli -- install
# Or choose another version explicitly:
cargo run -p fpk-cli -- install 26.3
# Launch the installed version (offline profile for local testing):
cargo run -p fpk-cli -- launch --username Player
```

**Limitations:** Microsoft account authentication is not implemented yet. The current `launch` command uses an offline profile for local testing; online multiplayer authentication is not provided.


## Isolated instances

The GUI stores each named instance under `<FPK_HOME>/instances/<instance-name>/` (or the platform data directory when `FPK_HOME` is unset). Each instance has its own `versions`, `assets`, `libraries`, `logs`, and native files, so installs and game data do not overwrite another instance. Instance folder names are normalized to safe directory names.
