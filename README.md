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
- Uses the platform data directory; set `FPK_HOME` to override it.
- Provides an Instances page to create instance folders and switch the active instance from the GUI.
- Installs the latest stable Fabric Loader profile for the selected Minecraft version in the active isolated instance.
- Downloads Fabric Maven libraries and merges Fabric launch metadata with the matching vanilla version.
- Provides a per-instance Mods page to copy and remove local mod JAR files.
- Searches Modrinth for Fabric projects compatible with the selected Minecraft version and installs verified JAR downloads into the active instance.
- Searches Modrinth for compatible modpacks and installs the selected release directly from the launcher.
- Imports client-side Modrinth `.mrpack` archives, installs the declared Minecraft and exact Fabric Loader versions, verifies downloaded files with SHA-1/SHA-512, and applies client overrides safely.

## Build
```sh
cargo build --release
cargo build --release -p fpk-gui
```

Run the desktop GUI with:
```sh
cargo run --release -p fpk-gui
```

The GUI currently provides version selection, install/repair, Fabric installation, an instance manager for creating and switching isolated game folders, a per-instance Mods page with Modrinth Fabric mod search, mod installation, modpack search/installation, and `.mrpack` import, and an offline-profile Play action. Preferences are saved automatically to `config.json` in the launcher data directory. In Settings, set **Java executable path** to a full path such as `/usr/lib/jvm/java-21-openjdk/bin/java`; leave it blank to use `JAVA_HOME` or Java from `PATH`. The launcher checks that the selected runtime meets the Minecraft version's minimum Java major version.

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


## Fabric and mods

1. Open **Settings** and select a Minecraft version.
2. Click **Install / Repair** to install the vanilla game files.
3. Click **Install Fabric**. FPK fetches the latest stable compatible Fabric Loader build and installs its libraries into the active instance.
4. Open **Mods** to copy local `.jar` files into that instance's `mods` folder, then launch the selected Fabric profile.

Fabric installation is currently available through the GUI for the active instance. The Mods page can search and install Fabric-compatible Modrinth projects for the selected Minecraft version, and can also copy local JAR files. It automatically installs dependencies marked **required** by Modrinth (including compatible exact-version dependencies), while optional dependencies remain opt-in. Review optional dependencies and project notes before launching. The Mods page can search compatible Modrinth modpacks and install their latest matching `.mrpack` release directly, or import a local `.mrpack` file: it installs the declared Minecraft/Fabric versions, client-side downloads, and `overrides`/`client-overrides`. Forge and NeoForge modpacks are not supported yet. Microsoft account authentication is still not implemented, and the launcher currently uses an offline profile.
