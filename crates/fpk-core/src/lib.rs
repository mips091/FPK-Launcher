pub mod config;

use anyhow::{Context, Result};
use futures_util::stream::{self, StreamExt, TryStreamExt};
use serde::Deserialize;
use sha1::{Digest, Sha1};
use std::{path::{Path, PathBuf}, io::{Read, Write}};

const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub latest: Latest,
    pub versions: Vec<VersionEntry>,
}
#[derive(Debug, Deserialize)]
pub struct Latest { pub release: String, pub snapshot: String }
#[derive(Debug, Deserialize, Clone)]
pub struct VersionEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
}

#[derive(Debug, Deserialize, serde::Serialize)]
pub struct VersionInfo {
    pub id: String,
    pub downloads: Downloads,
}
#[derive(Debug, Deserialize, serde::Serialize)]
pub struct Downloads { pub client: DownloadInfo }
#[derive(Debug, Deserialize, serde::Serialize)]
pub struct DownloadInfo { pub url: String, pub sha1: String, pub size: u64 }

pub fn game_dir() -> Result<PathBuf> {
    if let Some(custom) = std::env::var_os("FPK_HOME") {
        return Ok(PathBuf::from(custom));
    }
    let base = dirs_path()?;
    Ok(base.join("fpk-launcher"))
}

/// Returns an isolated game directory for a named instance.
/// The folder component is normalized to prevent path traversal.
fn instance_slug(name: &str) -> String {
    let slug: String = name.trim().chars().map(|ch| {
        if ch.is_ascii_alphanumeric() { ch.to_ascii_lowercase() } else { '-' }
    }).collect();
    let slug = slug.trim_matches('-').to_owned();
    if slug.is_empty() { "default".to_owned() } else { slug }
}

pub fn instance_dir(name: &str) -> Result<PathBuf> {
    Ok(game_dir()?.join("instances").join(instance_slug(name)))
}
fn dirs_path() -> Result<PathBuf> {
    #[cfg(target_os = "windows")]
    { return Ok(PathBuf::from(std::env::var_os("APPDATA").context("APPDATA not set")?)); }
    #[cfg(target_os = "macos")]
    { return Ok(PathBuf::from(std::env::var_os("HOME").context("HOME not set")?).join("Library/Application Support")); }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    { Ok(PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share").into_os_string()))) }
}

pub async fn fetch_manifest() -> Result<Manifest> {
    reqwest::Client::new().get(MANIFEST_URL).send().await?
        .error_for_status()?.json().await.context("invalid Mojang version manifest")
}

pub async fn install_client(version: &str) -> Result<PathBuf> {
    install_client_in_root(version, game_dir()?).await
}

pub async fn install_client_for_instance(version: &str, instance_name: &str) -> Result<PathBuf> {
    install_client_in_root(version, instance_dir(instance_name)?).await
}

async fn install_client_in_root(version: &str, root: PathBuf) -> Result<PathBuf> {
    let manifest = fetch_manifest().await?;
    let entry = manifest.versions.iter().find(|v| v.id == version)
        .context("version not found in Mojang manifest")?;
    let version_dir = root.join("versions").join(version);
    tokio::fs::create_dir_all(&version_dir).await?;
    let metadata: serde_json::Value = reqwest::get(&entry.url).await?.error_for_status()?.json().await?;
    let client_info: DownloadInfo = serde_json::from_value(
        metadata.get("downloads").and_then(|v| v.get("client")).cloned()
            .context("version metadata has no client download")?
    )?;
    let json_path = version_dir.join(format!("{version}.json"));
    tokio::fs::write(&json_path, serde_json::to_vec_pretty(&metadata)?).await?;
    let jar_path = version_dir.join(format!("{version}.jar"));
    let bytes = reqwest::get(&client_info.url).await?.error_for_status()?.bytes().await?;
    if bytes.len() as u64 != client_info.size {
        anyhow::bail!("download size mismatch; refusing to keep incomplete JAR");
    }
    let actual_sha1 = hex::encode(Sha1::digest(&bytes));
    if actual_sha1 != client_info.sha1.to_ascii_lowercase() {
        anyhow::bail!("SHA-1 mismatch for downloaded client; expected {}, got {}", client_info.sha1, actual_sha1);
    }
    let temp_path = version_dir.join(format!("{version}.jar.part"));
    let mut file = std::fs::File::create(&temp_path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    std::fs::rename(&temp_path, &jar_path)?;
    println!("Client downloaded and verified: {}", jar_path.display());
    Ok(jar_path)
}

pub fn list_versions<'a>(manifest: &'a Manifest, kind: &str) -> Vec<&'a VersionEntry> {
    manifest.versions.iter().filter(|v| kind == "all" || v.kind == kind).collect()
}

pub fn ensure_path(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path)?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct AssetIndexInfo { id: String, url: String, sha1: String, size: u64 }
#[derive(Debug, Deserialize)]
struct AssetObject { hash: String, size: u64 }
#[derive(Debug, Deserialize)]
struct LibraryInfo {
    downloads: Option<LibraryDownloads>,
    natives: Option<std::collections::HashMap<String, String>>,
    extract: Option<NativeExtract>,
}
#[derive(Debug, Deserialize)]
struct NativeExtract { exclude: Option<Vec<String>> }
#[derive(Debug, Deserialize)]
struct LibraryDownloads {
    artifact: Option<LibraryArtifact>,
    classifiers: Option<std::collections::HashMap<String, LibraryArtifact>>,
}
#[derive(Debug, Deserialize)]
struct LibraryArtifact { path: String, url: String, sha1: Option<String>, size: Option<u64> }

async fn download_checked(client: &reqwest::Client, url: &str, target: &Path, sha1: Option<&str>, size: Option<u64>) -> Result<()> {
    if target.exists() {
        let cached = tokio::fs::read(target).await?;
        let size_ok = size.map_or(true, |expected| cached.len() as u64 == expected);
        let hash_ok = sha1.map_or(true, |expected| hex::encode(Sha1::digest(&cached)) == expected.to_ascii_lowercase());
        if size_ok && hash_ok { return Ok(()); }
        tokio::fs::remove_file(target).await.context("remove invalid cached download")?;
    }
    // Retry transient network failures: asset CDN requests can time out on slower connections.
    let mut last_error = None;
    let mut downloaded = None;
    for attempt in 0..4 {
        match client.get(url).send().await {
            Ok(response) => match response.error_for_status() {
                Ok(response) => match response.bytes().await {
                    Ok(bytes) => {
                        let size_ok = size.map_or(true, |expected| bytes.len() as u64 == expected);
                        let hash_ok = sha1.map_or(true, |expected| {
                            hex::encode(Sha1::digest(&bytes)) == expected.to_ascii_lowercase()
                        });
                        if size_ok && hash_ok {
                            downloaded = Some(bytes);
                            break;
                        }
                        last_error = Some(anyhow::anyhow!(
                            "download verification failed for {} (size or SHA-1 mismatch)",
                            target.display()
                        ));
                    }
                    Err(error) => last_error = Some(error.into()),
                },
                Err(error) => last_error = Some(error.into()),
            },
            Err(error) => last_error = Some(error.into()),
        }
        if attempt < 3 {
            tokio::time::sleep(std::time::Duration::from_secs(2_u64 << attempt)).await;
        }
    }
    let bytes = downloaded.ok_or_else(|| {
        last_error.unwrap_or_else(|| anyhow::anyhow!("download failed for {}", target.display()))
            .context(format!("failed to download {} after 4 attempts", target.display()))
    })?;
    if let Some(parent) = target.parent() { tokio::fs::create_dir_all(parent).await?; }
    let temporary = target.with_extension("fpk-part");
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    std::fs::rename(temporary, target)?;
    Ok(())
}

/// Resolve the asset index, asset objects, and library artifacts listed in Mojang's
/// version metadata. The launcher deliberately stores them in the standard game layout.
pub async fn install_runtime_files(version: &str) -> Result<()> {
    install_runtime_files_in_root(version, game_dir()?).await
}

pub async fn install_runtime_files_for_instance(version: &str, instance_name: &str) -> Result<()> {
    install_runtime_files_in_root(version, instance_dir(instance_name)?).await
}

async fn install_runtime_files_in_root(version: &str, root: PathBuf) -> Result<()> {
    let client = reqwest::Client::builder()
        .pool_max_idle_per_host(16)
        .connect_timeout(std::time::Duration::from_secs(30))
        .timeout(std::time::Duration::from_secs(300))
        .build()?;
    let metadata_path = root.join("versions").join(version).join(format!("{version}.json"));
    let raw = tokio::fs::read(&metadata_path).await
        .with_context(|| format!("missing metadata; run install {version} first"))?;
    let value: serde_json::Value = serde_json::from_slice(&raw)?;
    if let Some(index) = value.get("assetIndex") {
        let index: AssetIndexInfo = serde_json::from_value(index.clone())?;
        let index_path = root.join("assets").join("indexes").join(format!("{}.json", index.id));
        download_checked(&client, &index.url, &index_path, Some(&index.sha1), Some(index.size)).await?;
        let bytes = tokio::fs::read(&index_path).await?;
        let parsed: serde_json::Value = serde_json::from_slice(&bytes)?;
        let objects: std::collections::HashMap<String, AssetObject> =
            serde_json::from_value(parsed.get("objects").cloned().context("asset index has no objects")?)?;
        let total = objects.len();
        let asset_root = root.join("assets").join("objects");
        let downloads = objects.into_values().map(|object| {
            let client = client.clone();
            let target = asset_root.join(format!("{}/{}", &object.hash[..2], object.hash));
            let url = format!("https://resources.download.minecraft.net/{}/{}", &object.hash[..2], object.hash);
            async move {
                download_checked(&client, &url, &target, Some(&object.hash), Some(object.size)).await
            }
        });
        stream::iter(downloads)
            .buffer_unordered(8)
            .try_collect::<Vec<_>>()
            .await
            .context("one or more asset downloads failed")?;
        println!("Assets ready: {} objects (up to 16 downloads at once)", total);
    }

    if let Some(libraries) = value.get("libraries").and_then(|v| v.as_array()) {
        let mut installed = 0usize;
        for entry in libraries {
            let library: LibraryInfo = serde_json::from_value(entry.clone())?;
            let downloads = library.downloads;
            if let Some(artifact) = downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
                let relative = Path::new(&artifact.path);
                if relative.is_absolute() || relative.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                    anyhow::bail!("unsafe library path in Mojang metadata");
                }
                let target = root.join("libraries").join(relative);
                download_checked(&client, &artifact.url, &target, artifact.sha1.as_deref(), artifact.size).await?;
                installed += 1;
            }
            if let Some(native_key) = library.natives.as_ref().and_then(|n| n.get("linux")) {
                let classifier = native_key.replace("${arch}", "64");
                if let Some(native) = downloads.as_ref().and_then(|d| d.classifiers.as_ref()).and_then(|c| c.get(&classifier)) {
                    let relative = Path::new(&native.path);
                    if relative.is_absolute() || relative.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                        anyhow::bail!("unsafe native library path in Mojang metadata");
                    }
                    let archive_path = root.join("libraries").join(relative);
                    download_checked(&client, &native.url, &archive_path, native.sha1.as_deref(), native.size).await?;
                    extract_native_archive(&archive_path, &root.join("versions").join(version).join("natives"), library.extract.as_ref())?;
                    installed += 1;
                }
            }
        }
        println!("Libraries ready: {} artifacts", installed);
    }
    Ok(())
}

fn extract_native_archive(archive_path: &Path, destination: &Path, rules: Option<&NativeExtract>) -> Result<()> {
    let exclusions = rules.and_then(|r| r.exclude.as_ref());
    let file = std::fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().to_owned();
        if exclusions.map_or(false, |items| items.iter().any(|prefix| name.starts_with(prefix))) {
            continue;
        }
        let relative = Path::new(&name);
        if relative.is_absolute() || relative.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            anyhow::bail!("unsafe path inside native archive: {name}");
        }
        let output = destination.join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&output)?;
        } else {
            if let Some(parent) = output.parent() { std::fs::create_dir_all(parent)?; }
            let mut target = std::fs::File::create(output)?;
            std::io::copy(&mut entry, &mut target)?;
            target.sync_all()?;
        }
    }
    Ok(())
}



fn fabric_maven_artifact_path(name: &str) -> Result<Option<String>> {
    let (coordinate, extension) = name.split_once('@').unwrap_or((name, "jar"));
    let parts: Vec<&str> = coordinate.split(':').collect();
    if !(3..=4).contains(&parts.len()) || extension.is_empty() { return Ok(None); }
    let (group, artifact, version) = (parts[0], parts[1], parts[2]);
    let classifier = parts.get(3).copied();
    let unsafe_segment = |part: &str| {
        part.is_empty() || part.contains('/') || part.contains('\\') || part == "." || part == ".."
    };
    if [group, artifact, version].iter().any(|part| unsafe_segment(part))
        || classifier.is_some_and(unsafe_segment)
        || unsafe_segment(extension)
    {
        anyhow::bail!("unsafe Maven coordinate: {name}");
    }
    let mut relative = format!("{}/{}/{}/{}-{}", group.replace('.', "/"), artifact, version, artifact, version);
    if let Some(classifier) = classifier { relative.push_str(&format!("-{classifier}")); }
    relative.push('.');
    relative.push_str(extension);
    let relative_path = Path::new(&relative);
    if relative_path.is_absolute() || relative_path.components().any(|component| !matches!(component, std::path::Component::Normal(_))) {
        anyhow::bail!("unsafe Maven artifact path: {name}");
    }
    Ok(Some(relative))
}

/// Installs the latest stable Fabric Loader profile into an isolated instance.
/// The vanilla game version must already be installed in that instance.
pub async fn install_fabric_for_instance(game_version: &str, instance_name: &str) -> Result<String> {
    install_fabric_profile_for_instance(game_version, instance_name, None).await
}

/// Installs a specific Fabric Loader version required by a modpack.
pub async fn install_fabric_version_for_instance(
    game_version: &str,
    loader_version: &str,
    instance_name: &str,
) -> Result<String> {
    install_fabric_profile_for_instance(game_version, instance_name, Some(loader_version)).await
}

async fn install_fabric_profile_for_instance(
    game_version: &str,
    instance_name: &str,
    requested_loader: Option<&str>,
) -> Result<String> {
    let root = instance_dir(instance_name)?;
    let vanilla_json_path = root.join("versions").join(game_version).join(format!("{game_version}.json"));
    let vanilla_jar_path = root.join("versions").join(game_version).join(format!("{game_version}.jar"));
    if !vanilla_json_path.is_file() || !vanilla_jar_path.is_file() {
        anyhow::bail!("install the vanilla Minecraft version first");
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()?;
    let mut versions_url = reqwest::Url::parse("https://meta.fabricmc.net/")?;
    versions_url.path_segments_mut().map_err(|_| anyhow::anyhow!("invalid Fabric API URL"))?
        .extend(["v2", "versions", "loader", game_version]);
    let loader_versions: serde_json::Value = client.get(versions_url).send().await?
        .error_for_status()?.json().await.context("invalid Fabric loader version list")?;
    let builds = loader_versions.as_array().context("Fabric loader version list is not an array")?;
    let selected = if let Some(requested) = requested_loader {
        builds.iter().find(|item| {
            item.get("loader").and_then(|loader| loader.get("version")).and_then(|v| v.as_str()) == Some(requested)
        }).context("the exact Fabric Loader version required by this modpack is unavailable")?
    } else {
        builds.iter().find(|item| {
            item.get("loader").and_then(|loader| loader.get("stable")).and_then(|v| v.as_bool()) == Some(true)
        }).or_else(|| builds.first())
            .context("Fabric has no loader build for this Minecraft version")?
    };
    let loader_version = selected.get("loader").and_then(|loader| loader.get("version"))
        .and_then(|value| value.as_str())
        .context("Fabric loader response has no version")?.to_owned();

    let mut profile_url = reqwest::Url::parse("https://meta.fabricmc.net/")?;
    profile_url.path_segments_mut().map_err(|_| anyhow::anyhow!("invalid Fabric API URL"))?
        .extend(["v2", "versions", "loader", game_version, &loader_version, "profile", "json"]);
    let fabric: serde_json::Value = client.get(profile_url).send().await?
        .error_for_status()?.json().await.context("invalid Fabric installer profile")?;
    let mut combined: serde_json::Value =
        serde_json::from_slice(&tokio::fs::read(&vanilla_json_path).await?)?;
    let fabric_main = fabric.get("mainClass").and_then(|v| v.as_str())
        .context("Fabric profile has no mainClass")?.to_owned();

    // Fabric's profile uses Maven coordinates rather than Mojang's downloads.artifact shape.
    let mut fabric_libraries = Vec::new();
    if let Some(libraries) = fabric.get("libraries").and_then(|v| v.as_array()) {
        for library in libraries {
            let Some(name) = library.get("name").and_then(|v| v.as_str()) else { continue };
            let Some(relative) = fabric_maven_artifact_path(name)? else { continue };
            let base_url = library.get("url").and_then(|v| v.as_str())
                .unwrap_or("https://maven.fabricmc.net/");
            let base_url = format!("{}/", base_url.trim_end_matches('/'));
            let artifact_url = format!("{base_url}{relative}");
            fabric_libraries.push(serde_json::json!({
                "name": name,
                "downloads": {
                    "artifact": {
                        "path": relative,
                        "url": artifact_url
                    }
                }
            }));
        }
    }

    let base_libraries = combined.get("libraries").and_then(|v| v.as_array())
        .cloned().unwrap_or_default();
    let mut merged_libraries = base_libraries;
    merged_libraries.extend(fabric_libraries);
    combined["libraries"] = serde_json::Value::Array(merged_libraries);

    if let Some(fabric_args) = fabric.get("arguments").and_then(|v| v.as_object()) {
        let mut merged_args = combined.get("arguments").and_then(|v| v.as_object())
            .cloned().unwrap_or_default();
        for key in ["jvm", "game"] {
            if let Some(extra) = fabric_args.get(key).and_then(|v| v.as_array()) {
                let entry = merged_args.entry(key.to_owned())
                    .or_insert_with(|| serde_json::Value::Array(Vec::new()));
                if let Some(existing) = entry.as_array_mut() { existing.extend(extra.iter().cloned()); }
            }
        }
        combined["arguments"] = serde_json::Value::Object(merged_args);
    }
    combined["mainClass"] = serde_json::Value::String(fabric_main);

    let profile_id = format!("fabric-loader-{loader_version}-{game_version}");
    combined["id"] = serde_json::Value::String(profile_id.clone());
    let version_dir = root.join("versions").join(&profile_id);
    tokio::fs::create_dir_all(&version_dir).await?;
    tokio::fs::write(
        version_dir.join(format!("{profile_id}.json")),
        serde_json::to_vec_pretty(&combined)?
    ).await?;
    tokio::fs::copy(&vanilla_jar_path, version_dir.join(format!("{profile_id}.jar"))).await?;

    install_runtime_files_in_root(&profile_id, root).await
        .context("could not download Fabric libraries and Minecraft runtime files")?;
    Ok(profile_id)
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModrinthProject {
    pub project_id: String,
    pub title: String,
    pub description: String,
    pub slug: String,
    pub downloads: u64,
    pub icon_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ModrinthSearchResponse {
    hits: Vec<ModrinthProject>,
}

/// Searches Modrinth for Fabric projects compatible with the selected Minecraft version.
pub async fn search_modrinth_fabric_mods(query: &str, game_version: &str) -> Result<Vec<ModrinthProject>> {
    let query = query.trim();
    if query.is_empty() {
        anyhow::bail!("enter a mod name to search");
    }
    let client = reqwest::Client::builder()
        .user_agent("FPK-Launcher/0.1.0 (https://github.com/mips091/FPK-Launcher)")
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let facets = serde_json::json!([
        [format!("versions:{game_version}")],
        ["categories:fabric"]
    ]).to_string();
    let response: ModrinthSearchResponse = client
        .get("https://api.modrinth.com/v2/search")
        .query(&[("query", query), ("facets", facets.as_str()), ("limit", "12")])
        .send().await?
        .error_for_status()?
        .json().await.context("invalid Modrinth search response")?;
    Ok(response.hits)
}


/// Searches Modrinth for modpacks that target the selected Minecraft version.
pub async fn search_modrinth_modpacks(query: &str, game_version: &str) -> Result<Vec<ModrinthProject>> {
    let query = query.trim();
    if query.is_empty() { anyhow::bail!("enter a modpack name to search"); }
    let client = reqwest::Client::builder()
        .user_agent("FPK-Launcher/0.1.0 (https://github.com/mips091/FPK-Launcher)")
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let facets = serde_json::json!([
        ["project_type:modpack"],
        [format!("versions:{game_version}")]
    ]).to_string();
    let response: ModrinthSearchResponse = client.get("https://api.modrinth.com/v2/search")
        .query(&[("query", query), ("facets", facets.as_str()), ("limit", "12")])
        .send().await?.error_for_status()?.json().await
        .context("invalid Modrinth modpack search response")?;
    Ok(response.hits)
}

/// Downloads the newest compatible .mrpack release and installs it into an isolated instance.
pub async fn download_and_install_modrinth_modpack_for_instance(
    project_id: &str,
    game_version: &str,
    instance_name: &str,
) -> Result<String> {
    if project_id.is_empty() || !project_id.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        anyhow::bail!("invalid Modrinth project ID");
    }
    let client = reqwest::Client::builder()
        .user_agent("FPK-Launcher/0.1.0 (https://github.com/mips091/FPK-Launcher)")
        .timeout(std::time::Duration::from_secs(180))
        .build()?;
    let endpoint = format!("https://api.modrinth.com/v2/project/{project_id}/version");
    let versions: Vec<serde_json::Value> = client.get(endpoint).send().await?
        .error_for_status()?.json().await.context("invalid Modrinth modpack versions response")?;
    let selected = versions.into_iter().find_map(|version| {
        let compatible = version.get("game_versions").and_then(|v| v.as_array())
            .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(game_version)));
        if !compatible { return None; }
        let files = version.get("files")?.as_array()?;
        files.iter().find(|file| {
            file.get("filename").and_then(|v| v.as_str())
                .is_some_and(|name| name.to_ascii_lowercase().ends_with(".mrpack"))
        }).cloned()
    }).context("no compatible .mrpack release found for this Minecraft version")?;
    let url = selected.get("url").and_then(|v| v.as_str())
        .context("Modrinth modpack file has no download URL")?;
    let parsed = reqwest::Url::parse(url)?;
    if parsed.scheme() != "https" || parsed.host_str() != Some("cdn.modrinth.com") {
        anyhow::bail!("Modrinth returned an unexpected modpack download host");
    }
    let bytes = client.get(parsed).send().await?.error_for_status()?.bytes().await?;
    if bytes.len() > 2 * 1024 * 1024 * 1024usize {
        anyhow::bail!("modpack archive exceeds the 2 GiB safety limit");
    }
    if let Some(size) = selected.get("size").and_then(|v| v.as_u64()) {
        if bytes.len() as u64 != size { anyhow::bail!("Modrinth modpack archive size mismatch"); }
    }
    if let Some(expected) = selected.get("hashes").and_then(|v| v.get("sha1")).and_then(|v| v.as_str()) {
        if hex::encode(Sha1::digest(&bytes)) != expected.to_ascii_lowercase() {
            anyhow::bail!("Modrinth modpack archive SHA-1 mismatch");
        }
    }
    let root = instance_dir(instance_name)?;
    tokio::fs::create_dir_all(&root).await?;
    let archive_path = root.join(".fpk-download.mrpack");
    tokio::fs::write(&archive_path, &bytes).await?;
    let result = install_modrinth_modpack_for_instance(&archive_path, instance_name).await;
    let _ = tokio::fs::remove_file(&archive_path).await;
    result
}

/// Downloads the newest Fabric-compatible version of a Modrinth project into an instance.
pub async fn install_modrinth_fabric_mod_for_instance(
    project_id: &str,
    game_version: &str,
    instance_name: &str,
) -> Result<String> {
    let client = reqwest::Client::builder()
        .user_agent("FPK-Launcher/0.1.0 (https://github.com/mips091/FPK-Launcher)")
        .timeout(std::time::Duration::from_secs(120))
        .build()?;
    let mods_dir = instance_dir(instance_name)?.join("mods");
    tokio::fs::create_dir_all(&mods_dir).await?;
    let mut visited = std::collections::HashSet::new();
    let mut installed = Vec::new();
    install_modrinth_project_recursive(
        &client, project_id, None, game_version, &mods_dir, &mut visited, &mut installed, 0
    ).await?;
    if installed.is_empty() {
        Ok("Mod and required dependencies were already installed.".to_owned())
    } else {
        Ok(format!("Installed {} (including required dependencies)", installed.join(", ")))
    }
}

#[allow(clippy::too_many_arguments)]
fn install_modrinth_project_recursive<'a>(
    client: &'a reqwest::Client,
    project_id: &'a str,
    version_id: Option<&'a str>,
    game_version: &'a str,
    mods_dir: &'a Path,
    visited: &'a mut std::collections::HashSet<String>,
    installed: &'a mut Vec<String>,
    depth: usize,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>> {
    Box::pin(async move {
        if depth > 20 {
            anyhow::bail!("Modrinth dependency chain is too deep (limit: 20)");
        }
        if project_id.is_empty() || !project_id.chars().all(|ch| ch.is_ascii_alphanumeric()) {
            anyhow::bail!("invalid Modrinth project ID");
        }
        if !visited.insert(project_id.to_owned()) {
            return Ok(());
        }

        let selected: serde_json::Value = if let Some(version_id) = version_id {
            if version_id.is_empty() || !version_id.chars().all(|ch| ch.is_ascii_alphanumeric()) {
                anyhow::bail!("invalid Modrinth dependency version ID");
            }
            client.get(format!("https://api.modrinth.com/v2/version/{version_id}"))
                .send().await?.error_for_status()?
                .json().await.context("invalid Modrinth dependency version response")?
        } else {
            let game_versions = serde_json::to_string(&[game_version])?;
            let loaders = serde_json::to_string(&["fabric"])?;
            let endpoint = format!("https://api.modrinth.com/v2/project/{project_id}/version");
            let versions: Vec<serde_json::Value> = client.get(endpoint)
                .query(&[("game_versions", game_versions.as_str()), ("loaders", loaders.as_str())])
                .send().await?.error_for_status()?
                .json().await.context("invalid Modrinth project version response")?;
            versions.into_iter().next().context("no Fabric version supports this Minecraft version")?
        };

        let supports_game = selected.get("game_versions").and_then(|value| value.as_array())
            .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(game_version)));
        let supports_fabric = selected.get("loaders").and_then(|value| value.as_array())
            .is_some_and(|items| items.iter().any(|item| item.as_str() == Some("fabric")));
        if !supports_game || !supports_fabric {
            anyhow::bail!("selected Modrinth dependency version is not compatible with Minecraft {game_version} and Fabric");
        }

        let dependencies = selected.get("dependencies").and_then(|value| value.as_array());
        if let Some(dependencies) = dependencies {
            for dependency in dependencies {
                let required = dependency.get("dependency_type").and_then(|value| value.as_str()) == Some("required");
                if !required { continue; }
                let dependency_version = dependency.get("version_id").and_then(|value| value.as_str());
                let dependency_project = if let Some(project) = dependency.get("project_id").and_then(|value| value.as_str()) {
                    project.to_owned()
                } else if let Some(version_id) = dependency_version {
                    let version_data: serde_json::Value = client
                        .get(format!("https://api.modrinth.com/v2/version/{version_id}"))
                        .send().await?.error_for_status()?
                        .json().await.context("invalid Modrinth dependency version response")?;
                    version_data.get("project_id").and_then(|value| value.as_str())
                        .context("Modrinth dependency version has no project ID")?.to_owned()
                } else {
                    continue;
                };
                install_modrinth_project_recursive(
                    client, &dependency_project, dependency_version, game_version,
                    mods_dir, visited, installed, depth + 1
                ).await?;
            }
        }

        let files = selected.get("files").and_then(|value| value.as_array())
            .context("Modrinth version has no files")?;
        let file = files.iter().find(|item| item.get("primary").and_then(|v| v.as_bool()) == Some(true))
            .or_else(|| files.first())
            .context("Modrinth version has no downloadable file")?;
        let filename = file.get("filename").and_then(|value| value.as_str())
            .context("Modrinth file has no filename")?;
        if !filename.to_ascii_lowercase().ends_with(".jar")
            || filename.contains('/') || filename.contains('\\') || filename == "." || filename == ".."
        {
            anyhow::bail!("Modrinth returned an unsafe or non-JAR filename");
        }
        let url = file.get("url").and_then(|value| value.as_str())
            .context("Modrinth file has no download URL")?;
        let parsed_url = reqwest::Url::parse(url)?;
        if parsed_url.scheme() != "https"
            || !parsed_url.host_str().is_some_and(|host| host == "cdn.modrinth.com" || host.ends_with(".modrinth.com"))
        {
            anyhow::bail!("refusing an untrusted Modrinth download URL");
        }
        let expected_sha1 = file.get("hashes").and_then(|value| value.get("sha1"))
            .and_then(|value| value.as_str());
        let expected_size = file.get("size").and_then(|value| value.as_u64());
        let destination = mods_dir.join(filename);
        if destination.exists() {
            return Ok(());
        }
        let bytes = client.get(parsed_url).send().await?.error_for_status()?.bytes().await?;
        if let Some(size) = expected_size {
            if bytes.len() as u64 != size { anyhow::bail!("Modrinth download size mismatch for {filename}"); }
        }
        if let Some(expected) = expected_sha1 {
            let actual = hex::encode(Sha1::digest(&bytes));
            if actual != expected.to_ascii_lowercase() {
                anyhow::bail!("Modrinth mod SHA-1 verification failed for {filename}");
            }
        }
        let temporary = destination.with_extension("jar.part");
        tokio::fs::write(&temporary, &bytes).await?;
        tokio::fs::rename(&temporary, &destination).await?;
        installed.push(filename.to_owned());
        Ok(())
    })
}


/// Installs a client-side Modrinth .mrpack into the selected isolated instance.
/// Supports vanilla and Fabric modpacks; server-only files and overrides are skipped.
pub async fn install_modrinth_modpack_for_instance(
    archive_path: &Path,
    instance_name: &str,
) -> Result<String> {
    let root = instance_dir(instance_name)?;
    let file = std::fs::File::open(archive_path)
        .with_context(|| format!("cannot open modpack archive: {}", archive_path.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("invalid .mrpack ZIP archive")?;
    let mut index_bytes = Vec::new();
    archive.by_name("modrinth.index.json")
        .context("this archive is missing modrinth.index.json")?
        .read_to_end(&mut index_bytes)?;
    let index: serde_json::Value = serde_json::from_slice(&index_bytes)
        .context("invalid Modrinth modpack index")?;
    if index.get("formatVersion").and_then(|v| v.as_u64()) != Some(1)
        || index.get("game").and_then(|v| v.as_str()) != Some("minecraft")
    {
        anyhow::bail!("unsupported Modrinth modpack format or game");
    }
    let dependencies = index.get("dependencies").and_then(|v| v.as_object())
        .context("modpack has no dependencies section")?;
    let game_version = dependencies.get("minecraft").and_then(|v| v.as_str())
        .context("modpack does not declare a Minecraft version")?.to_owned();
    let fabric_version = dependencies.get("fabric-loader").and_then(|v| v.as_str()).map(str::to_owned);
    if dependencies.contains_key("forge") || dependencies.contains_key("neoforge") {
        anyhow::bail!("this FPK build supports vanilla and Fabric modpacks; Forge/NeoForge packs are not supported yet");
    }

    // Prepare the exact game and loader version before adding pack files.
    install_client_for_instance(&game_version, instance_name).await?;
    install_runtime_files_for_instance(&game_version, instance_name).await?;
    let selected_profile = if let Some(expected_loader) = fabric_version {
        install_fabric_version_for_instance(&game_version, &expected_loader, instance_name).await?
    } else {
        game_version.clone()
    };

    let client = reqwest::Client::builder()
        .user_agent("FPK-Launcher/0.1.0 (https://github.com/mips091/FPK-Launcher)")
        .timeout(std::time::Duration::from_secs(120))
        .build()?;
    let mut installed_files = 0usize;
    if let Some(files) = index.get("files").and_then(|v| v.as_array()) {
        for item in files {
            let Some(env) = item.get("env").and_then(|v| v.get("client")).and_then(|v| v.as_str()) else {
                continue;
            };
            if env == "unsupported" { continue; }
            let relative = item.get("path").and_then(|v| v.as_str())
                .context("modpack file has no path")?;
            let relative_path = Path::new(relative);
            if relative_path.is_absolute()
                || relative_path.components().any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                anyhow::bail!("unsafe path in modpack index: {relative}");
            }
            let downloads = item.get("downloads").and_then(|v| v.as_array())
                .context("modpack file has no download URLs")?;
            let url = downloads.iter().filter_map(|v| v.as_str()).find(|url| {
                reqwest::Url::parse(url).is_ok_and(|parsed| parsed.scheme() == "https")
            }).context("modpack file has no HTTPS download URL")?;
            let hashes = item.get("hashes").and_then(|v| v.as_object())
                .context("modpack file has no hashes")?;
            let sha1 = hashes.get("sha1").and_then(|v| v.as_str());
            let sha512 = hashes.get("sha512").and_then(|v| v.as_str());
            if sha1.is_none() && sha512.is_none() {
                anyhow::bail!("modpack file has no supported checksum: {relative}");
            }
            let expected_size = item.get("fileSize").and_then(|v| v.as_u64());
            let target = root.join(relative_path);
            let bytes = client.get(url).send().await?.error_for_status()?.bytes().await?;
            if let Some(size) = expected_size {
                if bytes.len() as u64 != size {
                    anyhow::bail!("size mismatch while downloading modpack file {relative}");
                }
            }
            if let Some(expected) = sha1 {
                if hex::encode(Sha1::digest(&bytes)) != expected.to_ascii_lowercase() {
                    anyhow::bail!("SHA-1 mismatch while downloading modpack file {relative}");
                }
            }
            if let Some(expected) = sha512 {
                use sha2::Digest as _;
                let actual = hex::encode(sha2::Sha512::digest(&bytes));
                if actual != expected.to_ascii_lowercase() {
                    anyhow::bail!("SHA-512 mismatch while downloading modpack file {relative}");
                }
            }
            if let Some(parent) = target.parent() { tokio::fs::create_dir_all(parent).await?; }
            let temporary = target.with_extension("fpk-pack-part");
            tokio::fs::write(&temporary, &bytes).await?;
            tokio::fs::rename(&temporary, &target).await?;
            installed_files += 1;
        }
    }

    // Extract only client overrides. Never extract server-overrides or arbitrary ZIP paths.
    drop(archive);
    let file = std::fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    for prefix in ["overrides/", "client-overrides/"] {
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index)?;
            let name = entry.name().to_owned();
            let Some(relative) = name.strip_prefix(prefix) else { continue };
            if relative.is_empty() { continue; }
            let relative_path = Path::new(relative);
            if relative_path.is_absolute()
                || relative_path.components().any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                anyhow::bail!("unsafe override path in modpack archive: {name}");
            }
            let target = root.join(relative_path);
            if entry.is_dir() {
                std::fs::create_dir_all(&target)?;
            } else {
                if let Some(parent) = target.parent() { std::fs::create_dir_all(parent)?; }
                let temporary = target.with_extension("fpk-override-part");
                let mut output = std::fs::File::create(&temporary)?;
                std::io::copy(&mut entry, &mut output)?;
                output.sync_all()?;
                std::fs::rename(temporary, target)?;
            }
        }
    }
    Ok(format!("{selected_profile}|{installed_files}"))
}

fn java_executable(override_path: Option<&str>) -> Result<PathBuf> {
    if let Some(path) = override_path.map(str::trim).filter(|path| !path.is_empty()) {
        let path = PathBuf::from(path);
        if !path.is_file() {
            anyhow::bail!("selected Java executable does not exist: {}", path.display());
        }
        return Ok(path);
    }
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        let path = PathBuf::from(home).join("bin").join(if cfg!(windows) { "java.exe" } else { "java" });
        if path.is_file() { return Ok(path); }
    }
    Ok(PathBuf::from(if cfg!(windows) { "java.exe" } else { "java" }))
}

fn parse_java_major(version_output: &str) -> Option<u32> {
    let marker = version_output.find('"')?;
    let version = &version_output[marker + 1..];
    let version = version.split('"').next()?;
    let mut parts = version.split('.');
    let first = parts.next()?.parse::<u32>().ok()?;
    if first == 1 {
        parts.next()?.parse::<u32>().ok()
    } else {
        Some(first)
    }
}

fn validate_java(java: &Path, required_major: Option<u32>) -> Result<Option<u32>> {
    let output = std::process::Command::new(java)
        .arg("-version")
        .output()
        .with_context(|| format!("could not run Java at {}; install a compatible Java runtime and ensure it is on PATH", java.display()))?;
    if !output.status.success() {
        anyhow::bail!("Java at {} returned an error for -version", java.display());
    }
    let version_text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let detected = parse_java_major(&version_text)
        .context("could not determine Java version; check the runtime selected by JAVA_HOME or PATH")?;
    if let Some(required) = required_major {
        if detected < required {
            anyhow::bail!(
                "Minecraft requires Java {required} or newer, but FPK selected Java {detected} ({}). Install a newer runtime or update JAVA_HOME.",
                java.display()
            );
        }
    }
    Ok(Some(detected))
}

fn collect_jars(directory: &Path, output: &mut Vec<String>) -> Result<()> {
    if !directory.exists() { return Ok(()); }
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_jars(&path, output)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("jar") {
            output.push(path.to_string_lossy().into_owned());
        }
    }
    Ok(())
}

fn rule_matches(rule: &serde_json::Value) -> bool {
    if let Some(os) = rule.get("os") {
        if let Some(name) = os.get("name").and_then(|v| v.as_str()) {
            if name != "linux" { return false; }
        }
        if let Some(arch) = os.get("arch").and_then(|v| v.as_str()) {
            if arch != "x86_64" && arch != "amd64" { return false; }
        }
    }
    if let Some(features) = rule.get("features").and_then(|v| v.as_object()) {
        for (_feature, required) in features {
            if required.as_bool() != Some(false) { return false; }
        }
    }
    true
}

fn append_rule_argument(value: &serde_json::Value, output: &mut Vec<String>) {
    if let Some(text) = value.as_str() {
        output.push(text.to_owned());
    } else if let Some(array) = value.as_array() {
        for item in array { append_rule_argument(item, output); }
    } else if let Some(object) = value.as_object() {
        let rules = object.get("rules").and_then(|v| v.as_array());
        let allowed = if let Some(rules) = rules {
            let mut result = false;
            for rule in rules {
                if rule_matches(rule) {
                    result = rule.get("action").and_then(|v| v.as_str()) == Some("allow");
                }
            }
            result
        } else { true };
        if allowed {
            if let Some(inner) = object.get("value") { append_rule_argument(inner, output); }
        }
    }
}

/// Starts Minecraft as a separate process so the launcher remains responsive.
/// Process output is written to logs/fpk-launch.log for later troubleshooting.
/// This is an offline profile bootstrap; Microsoft account authentication is not yet included.
pub fn launch_game(version: &str, username: &str) -> Result<()> {
    launch_game_with_memory(version, username, 4)
}

/// Launches Minecraft with a user-selected heap size (clamped to 2–8 GiB).
pub fn launch_game_with_memory(version: &str, username: &str, memory_gb: u8) -> Result<()> {
    launch_game_with_runtime(version, username, memory_gb, None)
}

/// Launches Minecraft with an optional explicit Java executable path.
pub fn launch_game_with_runtime(
    version: &str,
    username: &str,
    memory_gb: u8,
    java_path: Option<&str>,
) -> Result<()> {
    launch_game_in_root(version, username, memory_gb, java_path, game_dir()?)
}

/// Launches an instance using its own versions, assets, libraries, natives and logs.
pub fn launch_game_for_instance(
    version: &str,
    username: &str,
    memory_gb: u8,
    java_path: Option<&str>,
    instance_name: &str,
) -> Result<()> {
    launch_game_in_root(version, username, memory_gb, java_path, instance_dir(instance_name)?)
}

fn launch_game_in_root(
    version: &str,
    username: &str,
    memory_gb: u8,
    java_path: Option<&str>,
    root: PathBuf,
) -> Result<()> {
    if username.trim().is_empty() { anyhow::bail!("username must not be empty"); }
    let version_dir = root.join("versions").join(version);
    let metadata_path = version_dir.join(format!("{version}.json"));
    let metadata: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&metadata_path).with_context(|| format!("version {version} is not installed"))?
    )?;
    let client_jar = version_dir.join(format!("{version}.jar"));
    if !client_jar.is_file() { anyhow::bail!("client JAR is missing; run fpk install {version}"); }

    let mut classpath = vec![client_jar.to_string_lossy().into_owned()];
    collect_jars(&root.join("libraries"), &mut classpath)?;
    let classpath = classpath.join(if cfg!(windows) { ";" } else { ":" });
    let natives = version_dir.join("natives");
    let assets_root = root.join("assets");
    let asset_index = metadata.get("assetIndex").and_then(|v| v.get("id")).and_then(|v| v.as_str()).unwrap_or(version);
    let uuid = uuid::Uuid::new_v4().to_string();
    let natives_string = natives.to_string_lossy().into_owned();
    let root_string = root.to_string_lossy().into_owned();
    let assets_string = assets_root.to_string_lossy().into_owned();
    let replacements = [
        ("{natives_directory}", natives_string.as_str()),
        ("{launcher_name}", "FPK"),
        ("{launcher_version}", "0.1.0"),
        ("{classpath}", classpath.as_str()),
        ("{classpath_separator}", if cfg!(windows) { ";" } else { ":" }),
        ("{auth_player_name}", username),
        ("{version_name}", version),
        ("{game_directory}", root_string.as_str()),
        ("{assets_root}", assets_string.as_str()),
        ("{assets_index_name}", asset_index),
        ("{auth_uuid}", uuid.as_str()),
        ("{auth_access_token}", "0"),
        ("{clientid}", "0"),
        ("{auth_xuid}", "0"),
        ("{user_type}", "legacy"),
        ("{version_type}", "release"),
        ("{resolution_width}", "1280"),
        ("{resolution_height}", "720"),
    ];
    let expand = |input: String| -> String {
        let mut result = input;
        for (key, value) in replacements { result = result.replace(key, value); }
        result
    };
    let mut jvm = Vec::new();
    if let Some(args) = metadata.get("arguments").and_then(|v| v.get("jvm")) {
        append_rule_argument(args, &mut jvm);
    } else {
        jvm.extend(["-Xmx2G".to_owned(), "-Djava.library.path={natives_directory}".to_owned()]);
    }
    let mut jvm: Vec<String> = jvm.into_iter().map(expand).collect();
    jvm.retain(|arg| !arg.starts_with("-Xmx") && !arg.starts_with("-Xms"));
    let memory_gb = memory_gb.clamp(2, 8);
    jvm.push("-Xms1G".to_owned());
    jvm.push(format!("-Xmx{memory_gb}G"));

    let classpath_flag = jvm.iter().position(|arg| {
        arg == "-cp" || arg == "-classpath" || arg == "--class-path"
    });
    if let Some(index) = classpath_flag {
        if index + 1 < jvm.len() {
            jvm[index + 1] = classpath.clone();
        } else {
            jvm.push(classpath.clone());
        }
    } else {
        jvm.push("-cp".to_owned());
        jvm.push(classpath.clone());
    }

    let mut game = Vec::new();
    if let Some(args) = metadata.get("arguments").and_then(|v| v.get("game")) {
        append_rule_argument(args, &mut game);
    } else if let Some(old) = metadata.get("minecraftArguments").and_then(|v| v.as_str()) {
        game.extend(old.split_whitespace().map(str::to_owned));
    }
    let game: Vec<String> = game.into_iter().map(expand).collect();
    let main_class = metadata.get("mainClass").and_then(|v| v.as_str()).context("version metadata has no mainClass")?;
    let java = java_executable(java_path)?;
    let required_java = metadata.get("javaVersion")
        .and_then(|value| value.get("majorVersion"))
        .and_then(|value| value.as_u64())
        .map(|major| major as u32);
    let detected_java = validate_java(&java, required_java)?;

    let log_dir = root.join("logs");
    std::fs::create_dir_all(&log_dir)?;
    let log_path = log_dir.join("fpk-launch.log");
    let mut log_file = std::fs::File::create(&log_path)
        .with_context(|| format!("could not create launch log at {}", log_path.display()))?;
    writeln!(log_file, "FPK launch: Minecraft {version}, username {username}")?;
    writeln!(log_file, "Java executable: {}", java.display())?;
    if let Some(major) = detected_java {
        writeln!(log_file, "Java major version: {major}")?;
    }
    let stderr_file = log_file.try_clone()?;

    let child = std::process::Command::new(&java)
        .args(jvm)
        .arg(main_class)
        .args(game)
        .current_dir(&root)
        .stdout(std::process::Stdio::from(log_file))
        .stderr(std::process::Stdio::from(stderr_file))
        .spawn()
        .with_context(|| format!("failed to start Java at {}; install a compatible Java runtime and ensure it is on PATH", java.display()))?;

    println!("Started Minecraft {version} as offline profile '{username}' (PID {}). Log: {}",
        child.id(), log_path.display());
    Ok(())
}


#[cfg(test)]
mod java_version_tests {
    use super::parse_java_major;

    #[test]
    fn parses_modern_java_versions() {
        assert_eq!(parse_java_major("openjdk version \"21.0.2\" 2024-01-16"), Some(21));
        assert_eq!(parse_java_major("java version \"17.0.10\" 2024-01-16"), Some(17));
    }

    #[test]
    fn parses_legacy_java_versions() {
        assert_eq!(parse_java_major("java version \"1.8.0_402\""), Some(8));
    }

    #[test]
    fn rejects_unrecognized_java_version_output() {
        assert_eq!(parse_java_major("not a java version"), None);
    }
}


#[cfg(test)]
mod instance_tests {
    use super::instance_slug;

    #[test]
    fn instance_names_become_safe_folder_names() {
        assert_eq!(instance_slug("Survival World"), "survival-world");
        assert_eq!(instance_slug("../../Outside"), "outside");
        assert_eq!(instance_slug("  "), "default");
    }
}

#[cfg(test)]
mod fabric_artifact_tests {
    use super::fabric_maven_artifact_path;

    #[test]
    fn builds_standard_maven_artifact_paths() {
        assert_eq!(
            fabric_maven_artifact_path("net.fabricmc:fabric-loader:0.18.4").unwrap(),
            Some("net/fabricmc/fabric-loader/0.18.4/fabric-loader-0.18.4.jar".to_owned())
        );
        assert_eq!(
            fabric_maven_artifact_path("org.example:runtime:1.2.3:natives-linux@zip").unwrap(),
            Some("org/example/runtime/1.2.3/runtime-1.2.3-natives-linux.zip".to_owned())
        );
    }

    #[test]
    fn rejects_unsafe_maven_coordinates() {
        assert!(fabric_maven_artifact_path("org.example:../../escape:1.0").is_err());
        assert!(fabric_maven_artifact_path("org.example:artifact:../escape").is_err());
        assert!(fabric_maven_artifact_path("org.example:artifact:1.0:../escape").is_err());
    }
}

