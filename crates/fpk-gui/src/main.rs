use eframe::egui;
use fpk_core::config::{load_config, save_config, LauncherConfig};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

const DEFAULT_VERSION: &str = "26.3";
const BG: egui::Color32 = egui::Color32::from_rgb(18, 20, 25);
const PANEL: egui::Color32 = egui::Color32::from_rgb(27, 30, 37);
const PANEL_2: egui::Color32 = egui::Color32::from_rgb(36, 40, 48);
const GREEN: egui::Color32 = egui::Color32::from_rgb(231, 171, 83);
const MUTED: egui::Color32 = egui::Color32::from_rgb(158, 164, 176);

enum TaskMessage { Status(String), Versions(Result<Vec<(String, String)>, String>), ModSearch(Result<Vec<fpk_core::ModrinthProject>, String>), ModpackSearch(Result<Vec<fpk_core::ModrinthProject>, String>), ModInstalled(String), ModpackInstalled(String), ProfileInstalled(String), Finished(Result<(), String>) }

struct FpkApp {
    version: String,
    username: String,
    status: String,
    busy: bool,
    receiver: Option<Receiver<TaskMessage>>,
    selected_page: usize,
    search: String,
    instance_name: String,
    memory_gb: u8,
    java_path: String,
    mod_source_path: String,
    mod_search_query: String,
    modpack_source_path: String,
    modpack_search_query: String,
    modpack_search_results: Vec<fpk_core::ModrinthProject>,
    mod_search_results: Vec<fpk_core::ModrinthProject>,
    available_versions: Vec<(String, String)>,
}

impl Default for FpkApp {
    fn default() -> Self {
        let config = load_config().unwrap_or_default();
        Self {
            version: config.version,
            username: config.username,
            status: "Ready to play. Install the game files first.".into(),
            busy: false,
            receiver: None,
            selected_page: 0,
            search: String::new(),
            instance_name: config.instance_name,
            memory_gb: config.memory_gb.clamp(2, 8),
            java_path: config.java_path,
            mod_source_path: String::new(),
            mod_search_query: String::new(),
            modpack_source_path: String::new(),
            modpack_search_query: String::new(),
            modpack_search_results: Vec::new(),
            mod_search_results: Vec::new(),
            available_versions: Vec::new(),
        }
    }
}

impl FpkApp {
    fn start_task(&mut self, launch: bool) {
        if self.busy { return; }
        let version = self.version.trim().to_owned();
        let username = self.username.trim().to_owned();
        let memory_gb = self.memory_gb;
        let java_path = self.java_path.trim().to_owned();
        let instance_name = self.instance_name.trim().to_owned();
        if instance_name.is_empty() { self.status = "Instance name cannot be empty.".into(); return; }
        if version.is_empty() { self.status = "Version cannot be empty.".into(); return; }
        if launch && username.is_empty() { self.status = "Username cannot be empty.".into(); return; }

        let (tx, rx): (Sender<TaskMessage>, Receiver<TaskMessage>) = mpsc::channel();
        self.receiver = Some(rx);
        self.busy = true;
        self.status = if launch { "Starting Minecraft...".into() } else { "Preparing downloads...".into() };

        thread::spawn(move || {
            let result = if launch {
                let _ = tx.send(TaskMessage::Status("Launching with temporary offline profile...".into()));
                let selected_java = if java_path.is_empty() { None } else { Some(java_path.as_str()) };
                fpk_core::launch_game_for_instance(&version, &username, memory_gb, selected_java, &instance_name).map_err(|e| format!("{e:#}"))
            } else {
                let _ = tx.send(TaskMessage::Status("Downloading Minecraft client...".into()));
                match tokio::runtime::Runtime::new() {
                    Ok(runtime) => runtime.block_on(async {
                        fpk_core::install_client_for_instance(&version, &instance_name).await?;
                        let _ = tx.send(TaskMessage::Status("Downloading assets and libraries (up to 16 at once)...".into()));
                        fpk_core::install_runtime_files_for_instance(&version, &instance_name).await
                    }).map_err(|e| format!("{e:#}")),
                    Err(e) => Err(e.to_string()),
                }
            };
            let _ = tx.send(TaskMessage::Finished(result));
        });
    }


    fn start_fabric_task(&mut self) {
        if self.busy { return; }
        let version = self.version.trim().to_owned();
        let instance_name = self.instance_name.trim().to_owned();
        if version.is_empty() || instance_name.is_empty() {
            self.status = "Instance name and Minecraft version are required.".into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        self.busy = true;
        self.status = "Installing Fabric Loader...".into();
        thread::spawn(move || {
            let result = match tokio::runtime::Runtime::new() {
                Ok(runtime) => runtime.block_on(async {
                    let _ = tx.send(TaskMessage::Status("Fetching Fabric Loader profile...".into()));
                    fpk_core::install_fabric_for_instance(&version, &instance_name).await
                        .map(|profile| {
                            let _ = tx.send(TaskMessage::ProfileInstalled(profile));
                        })
                }).map_err(|error| format!("{error:#}")),
                Err(error) => Err(error.to_string()),
            };
            let _ = tx.send(TaskMessage::Finished(result));
        });
    }


    fn selected_game_version(&self) -> String {
        self.version.strip_prefix("fabric-loader-")
            .and_then(|rest| rest.split_once('-').map(|(_, game)| game.to_owned()))
            .unwrap_or_else(|| self.version.clone())
    }

    fn start_mod_search(&mut self) {
        if self.busy { return; }
        let query = self.mod_search_query.trim().to_owned();
        let version = self.selected_game_version();
        if query.is_empty() {
            self.status = "Enter a mod name to search Modrinth.".into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        self.busy = true;
        self.status = "Searching Modrinth for compatible Fabric mods...".into();
        thread::spawn(move || {
            let result = match tokio::runtime::Runtime::new() {
                Ok(runtime) => runtime.block_on(fpk_core::search_modrinth_fabric_mods(&query, &version))
                    .map_err(|error| format!("{error:#}")),
                Err(error) => Err(error.to_string()),
            };
            let _ = tx.send(TaskMessage::ModSearch(result));
            let _ = tx.send(TaskMessage::Finished(Ok(())));
        });
    }

    fn start_mod_install(&mut self, project_id: String, title: String) {
        if self.busy { return; }
        let version = self.selected_game_version();
        let instance_name = self.instance_name.trim().to_owned();
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        self.busy = true;
        self.status = format!("Installing {title} from Modrinth...");
        thread::spawn(move || {
            let result = match tokio::runtime::Runtime::new() {
                Ok(runtime) => runtime.block_on(
                    fpk_core::install_modrinth_fabric_mod_for_instance(&project_id, &version, &instance_name)
                ).map(|filename| {
                    let _ = tx.send(TaskMessage::ModInstalled(filename));
                }).map_err(|error| format!("{error:#}")),
                Err(error) => Err(error.to_string()),
            };
            let _ = tx.send(TaskMessage::Finished(result));
        });
    }

    fn start_modpack_search(&mut self) {
        if self.busy { return; }
        let query = self.modpack_search_query.trim().to_owned();
        let version = self.selected_game_version();
        if query.is_empty() { self.status = "Enter a modpack name to search Modrinth.".into(); return; }
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        self.busy = true;
        self.status = "Searching Modrinth modpacks...".into();
        thread::spawn(move || {
            let result = match tokio::runtime::Runtime::new() {
                Ok(runtime) => runtime.block_on(fpk_core::search_modrinth_modpacks(&query, &version))
                    .map_err(|error| format!("{error:#}")),
                Err(error) => Err(error.to_string()),
            };
            let _ = tx.send(TaskMessage::ModpackSearch(result));
            let _ = tx.send(TaskMessage::Finished(Ok(())));
        });
    }

    fn start_modpack_project_install(&mut self, project_id: String, title: String) {
        if self.busy { return; }
        let version = self.selected_game_version();
        let instance_name = self.instance_name.trim().to_owned();
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        self.busy = true;
        self.status = format!("Downloading and installing {title}...");
        thread::spawn(move || {
            let result = match tokio::runtime::Runtime::new() {
                Ok(runtime) => runtime.block_on(
                    fpk_core::download_and_install_modrinth_modpack_for_instance(&project_id, &version, &instance_name)
                ).map(|summary| {
                    let _ = tx.send(TaskMessage::ModpackInstalled(summary));
                }).map_err(|error| format!("{error:#}")),
                Err(error) => Err(error.to_string()),
            };
            let _ = tx.send(TaskMessage::Finished(result));
        });
    }

    fn start_modpack_install(&mut self, archive_path: std::path::PathBuf) {
        if self.busy { return; }
        let instance_name = self.instance_name.trim().to_owned();
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        self.busy = true;
        self.status = "Installing Modrinth modpack into the active instance...".into();
        thread::spawn(move || {
            let result = match tokio::runtime::Runtime::new() {
                Ok(runtime) => runtime.block_on(
                    fpk_core::install_modrinth_modpack_for_instance(&archive_path, &instance_name)
                ).map(|summary| {
                    let _ = tx.send(TaskMessage::ModpackInstalled(summary));
                }).map_err(|error| format!("{error:#}")),
                Err(error) => Err(error.to_string()),
            };
            let _ = tx.send(TaskMessage::Finished(result));
        });
    }

    fn load_versions(&mut self) {
        if self.busy { return; }
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        self.busy = true;
        self.status = "Fetching official Mojang version list...".into();
        thread::spawn(move || {
            let result = match tokio::runtime::Runtime::new() {
                Ok(runtime) => runtime.block_on(async {
                    let manifest = fpk_core::fetch_manifest().await?;
                    let versions = fpk_core::list_versions(&manifest, "all")
                        .iter()
                        .take(150)
                        .map(|entry| (entry.id.clone(), entry.kind.clone()))
                        .collect::<Vec<_>>();
                    Ok::<_, anyhow::Error>(versions)
                }).map_err(|e| format!("{e:#}")),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(TaskMessage::Versions(result));
            let _ = tx.send(TaskMessage::Finished(Ok(())));
        });
    }

    fn poll_task(&mut self) {
        let mut finished = false;
        if let Some(rx) = &self.receiver {
            while let Ok(message) = rx.try_recv() {
                match message {
                    TaskMessage::Status(s) => self.status = s,
                    TaskMessage::Versions(Ok(versions)) => {
                        self.available_versions = versions;
                        self.status = format!("Loaded {} versions from Mojang.", self.available_versions.len());
                    }
                    TaskMessage::Versions(Err(e)) => self.status = format!("Could not load versions: {e}"),
                    TaskMessage::ModSearch(Ok(results)) => {
                        self.mod_search_results = results;
                        self.status = format!("Found {} compatible Modrinth projects.", self.mod_search_results.len());
                    }
                    TaskMessage::ModSearch(Err(error)) => self.status = format!("Modrinth search failed: {error}"),
                    TaskMessage::ModpackSearch(Ok(results)) => {
                        self.modpack_search_results = results;
                        self.status = format!("Found {} compatible Modrinth modpacks.", self.modpack_search_results.len());
                    }
                    TaskMessage::ModpackSearch(Err(error)) => self.status = format!("Modrinth modpack search failed: {error}"),
                    TaskMessage::ModInstalled(filename) => self.status = format!("Installed Modrinth mod: {filename}"),
                    TaskMessage::ModpackInstalled(summary) => {
                        if let Some((profile, count)) = summary.split_once('|') {
                            self.version = profile.to_owned();
                            self.status = format!("Modpack installed: {count} files. Active profile: {profile}");
                        } else {
                            self.status = summary;
                        }
                    },
                    TaskMessage::ProfileInstalled(profile) => {
                        self.version = profile.clone();
                        self.status = format!("Fabric installed and selected: {profile}");
                    },
                    TaskMessage::Finished(Ok(())) => { self.status = "Task completed successfully.".into(); finished = true; }
                    TaskMessage::Finished(Err(e)) => { self.status = format!("Error: {e}"); finished = true; }
                }
            }
        }
        if finished { self.busy = false; self.receiver = None; }
    }

    fn accent_button(ui: &mut egui::Ui, label: &str, size: egui::Vec2) -> egui::Response {
        ui.add_sized(size, egui::Button::new(egui::RichText::new(label).strong().color(egui::Color32::from_rgb(5, 25, 19)))
            .fill(GREEN).stroke(egui::Stroke::new(1.0, GREEN)))
    }

    fn draw_sidebar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("sidebar").exact_width(184.0).resizable(false).show(ctx, |ui| {
            ui.add_space(22.0);
            ui.horizontal(|ui| {
                ui.add_space(17.0);
                ui.label(egui::RichText::new("F").size(27.0).strong().color(GREEN));
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("FPK").size(20.0).strong().color(egui::Color32::WHITE));
                    ui.label(egui::RichText::new("MINECRAFT").size(9.0).strong().color(MUTED));
                });
            });
            ui.add_space(30.0);
            for (i, (icon, label)) in [("", "Library"), ("", "Discover"), ("", "Instances"), ("", "Mods"), ("", "Downloads"), ("", "Settings")].iter().enumerate() {
                let page = match i { 4 => 5, 5 => 4, _ => i };
                let selected = self.selected_page == page;
                let fill = if selected { egui::Color32::from_rgb(54, 43, 30) } else { BG };
                let color = if selected { GREEN } else { MUTED };
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    let response = ui.add_sized([158.0, 43.0], egui::Button::new(
                        egui::RichText::new(format!("{}", label)).size(14.0).color(color)
                    ).fill(fill).stroke(egui::Stroke::NONE));
                    if response.clicked() { self.selected_page = page; }
                });
                ui.add_space(5.0);
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.add_space(18.0);
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(egui::RichText::new("FPK  |  0.1.0").size(11.0).color(MUTED));
                });
                ui.add_space(14.0);
            });
        });
    }

    fn draw_header(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("header").exact_height(66.0).show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(24.0);
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(match self.selected_page { 0 => "Your library", 1 => "Discover", 2 => "Instances", 3 => "Mods", 4 => "Preferences", _ => "Downloads" }).size(21.0).strong().color(egui::Color32::WHITE));
                    ui.label(egui::RichText::new("Minecraft Java Edition  |  Offline profile").size(11.0).color(MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(18.0);
                    if Self::accent_button(ui, "Create instance", [154.0, 38.0].into()).clicked() {
                        self.selected_page = 4;
                        self.status = "Set the instance name and version, then use Install / Repair.".into();
                    }
                    ui.add_sized([230.0, 38.0], egui::TextEdit::singleline(&mut self.search).hint_text("Search your instances"));
                    ui.add_space(10.0);
                });
            });
        });
    }

    fn draw_hero(&mut self, ui: &mut egui::Ui) {
        let available = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(available, 202.0), egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 16.0, egui::Color32::from_rgb(48, 43, 37));
        painter.rect_filled(egui::Rect::from_min_max(rect.left_top(), egui::pos2(rect.right(), rect.top() + 120.0)), 16.0, egui::Color32::from_rgb(75, 62, 47));
        let horizon = rect.top() + 135.0;
        painter.circle_filled(egui::pos2(rect.right() - 112.0, rect.top() + 62.0), 23.0, egui::Color32::from_rgb(220, 178, 108));
        let peaks = vec![
            egui::pos2(rect.left() + available * 0.48, horizon),
            egui::pos2(rect.left() + available * 0.65, rect.top() + 38.0),
            egui::pos2(rect.left() + available * 0.82, horizon),
            egui::pos2(rect.left() + available * 0.94, rect.top() + 76.0),
            rect.right_bottom(),
            egui::pos2(rect.left(), rect.bottom()),
        ];
        painter.add(egui::Shape::convex_polygon(peaks, egui::Color32::from_rgb(35, 34, 33), egui::Stroke::NONE));
        painter.rect_filled(rect, 16.0, egui::Color32::from_rgba_unmultiplied(10, 12, 16, 48));
        let content = rect.shrink(24.0);
        ui.allocate_ui_at_rect(content, |ui| {
            ui.vertical(|ui| {
                ui.label(egui::RichText::new("YOUR ACTIVE WORLD  /  JAVA EDITION").size(10.0).strong().color(GREEN));
                ui.add_space(7.0);
                ui.label(egui::RichText::new(&self.instance_name).size(32.0).strong().color(egui::Color32::WHITE));
                ui.label(egui::RichText::new(format!("Vanilla Minecraft  {}", self.version)).size(13.0).color(egui::Color32::from_rgb(225, 222, 216)));
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if Self::accent_button(ui, if self.busy { "Launching…" } else { "Play" }, [116.0, 40.0].into()).clicked() { self.start_task(true); }
                    if ui.add_sized([118.0, 40.0], egui::Button::new("Configure").fill(PANEL_2)).clicked() { self.selected_page = 4; }
                });
            });
        });
    }

    fn draw_home(&mut self, ui: &mut egui::Ui) {
        ui.add_space(18.0);
        self.draw_hero(ui);
        ui.add_space(25.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("INSTALLED INSTANCES").size(12.0).strong().color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let count = fpk_core::game_dir().ok().and_then(|path| std::fs::read_dir(path.join("instances")).ok()).map(|entries| entries.filter_map(Result::ok).filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false)).count()).unwrap_or(0);
                ui.label(egui::RichText::new(format!("{count} profiles")).size(12.0).color(MUTED));
            });
        });
        ui.add_space(10.0);
        if self.search.is_empty() || self.instance_name.to_lowercase().contains(&self.search.to_lowercase()) {
            egui::Frame::group(ui.style()).fill(PANEL).stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(53, 57, 65))).show(ui, |ui| {
                ui.set_min_height(106.0);
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(110.0, 78.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 8.0, egui::Color32::from_rgb(67, 56, 43));
                    ui.painter().circle_filled(egui::pos2(rect.right() - 25.0, rect.top() + 22.0), 12.0, egui::Color32::from_rgb(220, 178, 108));
                    ui.painter().add(egui::Shape::convex_polygon(vec![egui::pos2(rect.left(), rect.bottom()), egui::pos2(rect.left()+45.0, rect.top()+25.0), egui::pos2(rect.right(), rect.bottom())], egui::Color32::from_rgb(35, 34, 33), egui::Stroke::NONE));
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(&self.instance_name).size(17.0).strong().color(egui::Color32::WHITE));
                        ui.label(egui::RichText::new(format!("Minecraft {}  |  Vanilla", self.version)).size(12.0).color(MUTED));
                        ui.add_space(8.0);
                        ui.label(egui::RichText::new("Ready to launch").size(11.0).color(GREEN));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if Self::accent_button(ui, "▶  Play", [96.0, 38.0].into()).clicked() { self.start_task(true); }
                    });
                });
            });
        } else {
            ui.label(egui::RichText::new("No instance matches your search.").color(MUTED));
        }
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            if ui.add_sized([170.0, 42.0], egui::Button::new("Add instance").fill(PANEL_2)).clicked() { self.selected_page = 4; }
            if ui.add_sized([170.0, 42.0], egui::Button::new("Install / repair").fill(PANEL_2)).clicked() { self.start_task(false); }
        });
    }

    fn draw_instances(&mut self, ui: &mut egui::Ui) {
        ui.add_space(24.0);
        ui.heading("Your instances");
        ui.label(egui::RichText::new("Each instance keeps its own Minecraft files, worlds, mods and settings folder.").color(MUTED));
        ui.add_space(16.0);

        let instances_root = fpk_core::game_dir().map(|path| path.join("instances"));
        let mut names = match instances_root {
            Ok(path) => {
                let _ = std::fs::create_dir_all(&path);
                std::fs::read_dir(path).map(|entries| entries.filter_map(|entry| {
                    let entry = entry.ok()?;
                    if !entry.file_type().ok()?.is_dir() { return None; }
                    Some(entry.file_name().to_string_lossy().into_owned())
                }).collect::<Vec<_>>()).unwrap_or_default()
            }
            Err(_) => Vec::new(),
        };
        names.sort();
        let mut activate: Option<String> = None;
        egui::Frame::group(ui.style()).fill(PANEL).show(ui, |ui| {
            ui.set_min_width(560.0);
            if names.is_empty() {
                ui.label(egui::RichText::new("No instances yet. Create one to get started.").color(MUTED));
            }
            for name in &names {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(name).strong().color(egui::Color32::WHITE));
                        ui.label(egui::RichText::new(if name == &self.instance_name { "Active instance" } else { "Separate game directory" }).size(10.0).color(MUTED));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if name != &self.instance_name && ui.button("Select").clicked() {
                            activate = Some(name.clone());
                        } else if name == &self.instance_name {
                            ui.label(egui::RichText::new("Selected").color(GREEN));
                        }
                    });
                });
                ui.separator();
            }
        });
        if let Some(name) = activate {
            self.instance_name = name;
            self.status = "Instance selected. Install or Play to use it.".into();
        }
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            if Self::accent_button(ui, "＋  Create instance", [170.0, 40.0].into()).clicked() {
                let base = "New Instance";
                let mut candidate = base.to_owned();
                let mut suffix = 2;
                while names.iter().any(|existing| existing == &candidate.to_lowercase().replace(' ', "-")) {
                    candidate = format!("{base} {suffix}");
                    suffix += 1;
                }
                match fpk_core::instance_dir(&candidate).and_then(|path| std::fs::create_dir_all(path).map_err(Into::into)) {
                    Ok(()) => {
                        self.instance_name = candidate;
                        self.selected_page = 4;
                        self.status = "Instance folder created. Choose a Minecraft version, then Install / Repair.".into();
                    }
                    Err(error) => self.status = format!("Could not create instance: {error:#}"),
                }
            }
            if ui.button("Open settings").clicked() { self.selected_page = 4; }
        });
    }


    fn draw_mods(&mut self, ui: &mut egui::Ui) {
        ui.add_space(24.0);
        ui.heading("Mods");
        ui.label(egui::RichText::new(format!("Manage .jar mods for instance: {}", self.instance_name)).color(MUTED));
        ui.add_space(14.0);
        let mods_dir = fpk_core::instance_dir(&self.instance_name).map(|path| path.join("mods"));
        if let Ok(dir) = &mods_dir {
            if let Err(error) = std::fs::create_dir_all(dir) {
                ui.colored_label(egui::Color32::LIGHT_RED, format!("Cannot open mods folder: {error}"));
                return;
            }
            ui.horizontal(|ui| {
                ui.label("Local mod JAR path");
            });
            ui.horizontal(|ui| {
                ui.add_sized([420.0, 32.0], egui::TextEdit::singleline(&mut self.mod_source_path).hint_text("/path/to/mod.jar"));
                if Self::accent_button(ui, "＋ Add mod", [110.0, 32.0].into()).clicked() {
                    let source = std::path::PathBuf::from(self.mod_source_path.trim());
                    if source.extension().and_then(|ext| ext.to_str()) != Some("jar") || !source.is_file() {
                        self.status = "Select an existing .jar file.".into();
                    } else if let Some(file_name) = source.file_name() {
                        let destination = dir.join(file_name);
                        if destination.exists() {
                            self.status = "That mod is already installed in this instance.".into();
                        } else {
                            match std::fs::copy(&source, &destination) {
                                Ok(_) => {
                                    self.mod_source_path.clear();
                                    self.status = format!("Added mod: {}", file_name.to_string_lossy());
                                }
                                Err(error) => self.status = format!("Could not add mod: {error}"),
                            }
                        }
                    }
                }
            });
            ui.label(egui::RichText::new("Add local JAR files, search Modrinth for Fabric mods, or import a .mrpack modpack into this instance.").size(10.0).color(MUTED));
            ui.add_space(18.0);
            ui.heading("Discover Modrinth modpacks");
            ui.horizontal(|ui| {
                ui.add_sized([360.0, 32.0], egui::TextEdit::singleline(&mut self.modpack_search_query).hint_text("Search modpacks (e.g. Better MC)"));
                if ui.add_enabled(!self.busy, egui::Button::new("Search packs")).clicked() {
                    self.start_modpack_search();
                }
            });
            let mut install_pack: Option<(String, String)> = None;
            for pack in &self.modpack_search_results {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(&pack.title).strong().color(egui::Color32::WHITE));
                        ui.label(egui::RichText::new(format!("{} downloads · {}", pack.downloads, pack.description)).size(10.0).color(MUTED));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(!self.busy, egui::Button::new("Install pack")).clicked() {
                            install_pack = Some((pack.project_id.clone(), pack.title.clone()));
                        }
                    });
                });
                ui.separator();
            }
            if let Some((project_id, title)) = install_pack {
                self.start_modpack_project_install(project_id, title);
            }
            ui.add_space(16.0);
            ui.heading("Install Modrinth modpack");
            ui.horizontal(|ui| {
                ui.add_sized([420.0, 32.0], egui::TextEdit::singleline(&mut self.modpack_source_path).hint_text("/path/to/modpack.mrpack"));
                if ui.add_enabled(!self.busy, egui::Button::new("Install pack")).clicked() {
                    let path = std::path::PathBuf::from(self.modpack_source_path.trim());
                    if path.extension().and_then(|ext| ext.to_str()) != Some("mrpack") || !path.is_file() {
                        self.status = "Select an existing .mrpack file.".into();
                    } else {
                        self.start_modpack_install(path);
                        self.modpack_source_path.clear();
                    }
                }
            });
            ui.label(egui::RichText::new("Imports client files and overrides, installs the required Minecraft/Fabric version, and skips server-only files. Forge/NeoForge packs are not supported yet.").size(10.0).color(MUTED));
            ui.add_space(18.0);
            ui.heading("Discover Fabric mods on Modrinth");
            ui.horizontal(|ui| {
                ui.add_sized([360.0, 32.0], egui::TextEdit::singleline(&mut self.mod_search_query).hint_text("Search mods (e.g. Sodium)"));
                if ui.add_enabled(!self.busy, egui::Button::new("Search")).clicked() {
                    self.start_mod_search();
                }
            });
            let mut install_project: Option<(String, String)> = None;
            for project in &self.mod_search_results {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(&project.title).strong().color(egui::Color32::WHITE));
                        ui.label(egui::RichText::new(format!("{} downloads · {}", project.downloads, project.description)).size(10.0).color(MUTED));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(!self.busy, egui::Button::new("Install")).clicked() {
                            install_project = Some((project.project_id.clone(), project.title.clone()));
                        }
                    });
                });
                ui.separator();
            }
            if let Some((project_id, title)) = install_project {
                self.start_mod_install(project_id, title);
            }
            ui.add_space(18.0);
            ui.heading("Installed mods");
            let mut jars = std::fs::read_dir(dir).map(|entries| entries.filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("jar")).collect::<Vec<_>>()).unwrap_or_default();
            jars.sort();
            if jars.is_empty() {
                ui.label(egui::RichText::new("No mods installed in this instance.").color(MUTED));
            }
            let mut remove: Option<std::path::PathBuf> = None;
            for jar in &jars {
                ui.horizontal(|ui| {
                    ui.label(jar.file_name().unwrap_or_default().to_string_lossy());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Remove").clicked() { remove = Some(jar.clone()); }
                    });
                });
                ui.separator();
            }
            if let Some(path) = remove {
                match std::fs::remove_file(&path) {
                    Ok(()) => self.status = format!("Removed mod: {}", path.file_name().unwrap_or_default().to_string_lossy()),
                    Err(error) => self.status = format!("Could not remove mod: {error}"),
                }
            }
        } else if let Err(error) = mods_dir {
            ui.colored_label(egui::Color32::LIGHT_RED, format!("Cannot resolve instance folder: {error}"));
        }
    }

    fn draw_settings(&mut self, ui: &mut egui::Ui) {
        ui.add_space(24.0);
        ui.heading("Game settings");
        ui.label(egui::RichText::new("Configure your Minecraft installation").color(MUTED));
        ui.add_space(20.0);
        egui::Frame::group(ui.style()).fill(PANEL).show(ui, |ui| {
            ui.set_max_width(520.0);
            ui.label("Instance name");
            ui.text_edit_singleline(&mut self.instance_name);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label("Minecraft version");
                if ui.add_enabled(!self.busy, egui::Button::new("Refresh list")).clicked() {
                    self.load_versions();
                }
            });
            if self.available_versions.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_sized([180.0, 30.0], egui::TextEdit::singleline(&mut self.version));
                    ui.label(egui::RichText::new("Enter a version ID or refresh the Mojang list").size(10.0).color(MUTED));
                });
            } else {
                egui::ComboBox::from_id_salt("minecraft_version")
                    .selected_text(&self.version)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for (id, kind) in &self.available_versions {
                            ui.selectable_value(&mut self.version, id.clone(), format!("{id}  ·  {kind}"));
                        }
                    });
                ui.label(egui::RichText::new(format!("{} versions loaded · Mojang official manifest", self.available_versions.len())).size(10.0).color(MUTED));
            }
            ui.add_space(12.0);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label("Memory allocation");
                ui.add(egui::Slider::new(&mut self.memory_gb, 2..=8).suffix(" GB"));
            });
            ui.add_space(14.0);
            ui.label("Java executable path (optional)");
            ui.text_edit_singleline(&mut self.java_path);
            ui.label(egui::RichText::new("Leave blank to use JAVA_HOME or Java from PATH. Example: /usr/lib/jvm/java-21-openjdk/bin/java").size(10.0).color(MUTED));
            ui.add_space(12.0);
            ui.label("Offline username (temporary)");
            ui.text_edit_singleline(&mut self.username);
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.busy, egui::Button::new("Install / Repair").min_size([150.0, 40.0].into())).clicked() { self.start_task(false); }
                if ui.add_enabled(!self.busy, egui::Button::new("Install Fabric").min_size([125.0, 40.0].into())).clicked() { self.start_fabric_task(); }
                if Self::accent_button(ui, "▶  Play", [110.0, 40.0].into()).clicked() { self.start_task(true); }
            });
        });
    }
}

impl eframe::App for FpkApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_task();
        let saved_values = (self.version.clone(), self.username.clone(), self.instance_name.clone(), self.memory_gb, self.java_path.clone());
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
        let mut style = (*ctx.style()).clone();
        style.visuals.dark_mode = true;
        style.visuals.window_fill = PANEL;
        style.visuals.panel_fill = BG;
        style.visuals.extreme_bg_color = egui::Color32::from_rgb(14, 16, 20);
        style.visuals.widgets.inactive.bg_fill = PANEL_2;
        style.visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(57, 51, 43);
        style.visuals.selection.bg_fill = egui::Color32::from_rgb(125, 86, 39);
        ctx.set_style(style);

        self.draw_sidebar(ctx);
        self.draw_header(ctx);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(28, 10))).show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                match self.selected_page {
                    0 => self.draw_home(ui),
                    2 => self.draw_instances(ui),
                    3 => self.draw_mods(ui),
                    4 => self.draw_settings(ui),
                    _ => {
                        ui.add_space(30.0);
                        ui.heading(match self.selected_page { 1 => "Discover", 2 => "Instances", 3 => "Mods", 5 => "Downloads", _ => "Library" });
                        ui.label(egui::RichText::new("This section is being built. Your installed game is available in Library.").color(MUTED));
                        if ui.button("Back to Library").clicked() { self.selected_page = 0; }
                    }
                }
                ui.add_space(18.0);
                egui::Frame::group(ui.style()).fill(PANEL).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if self.busy { ui.spinner(); } else { ui.label(egui::RichText::new("●").color(GREEN)); }
                        ui.label(egui::RichText::new(&self.status).color(if self.status.starts_with("Error:") { egui::Color32::LIGHT_RED } else { MUTED }));
                    });
                });
                ui.add_space(8.0);
                ui.label(egui::RichText::new("Microsoft account authentication is not implemented yet. Offline mode cannot join authenticated online servers.").size(10.0).color(MUTED));
            });
        });

        let current_values = (self.version.clone(), self.username.clone(), self.instance_name.clone(), self.memory_gb, self.java_path.clone());
        if current_values != saved_values {
            let config = LauncherConfig {
                version: current_values.0,
                username: current_values.1,
                instance_name: current_values.2,
                memory_gb: current_values.3,
                java_path: current_values.4,
            };
            if let Err(error) = save_config(&config) {
                self.status = format!("Could not save settings: {error:#}");
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1120.0, 720.0]).with_min_inner_size([850.0, 600.0]).with_title("FPK Launcher"),
        ..Default::default()
    };
    eframe::run_native("FPK Launcher", options, Box::new(|_cc| Ok(Box::new(FpkApp::default()))))
}
