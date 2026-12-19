//! Updates from GitHub Releases: finds a newer release, downloads its
//! `Letmedive.zip`, checks it, and swaps it in for the running app, which
//! then reopens. Only the bundled app updates; `cargo run` never does.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use futures_util::StreamExt as _;
use serde_json::Value;

use crate::mac::permissions;

/// The app's version. `scripts/bundle.sh` passes the version it writes into
/// Info.plist, which the release workflow takes from the release tag.
pub const VERSION: &str = match option_env!("LETMEDIVE_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

const ASSET: &str = "Letmedive.zip";

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub page: String,
    pub zip_url: String,
}

fn repo() -> String {
    std::env::var("LETMEDIVE_UPDATE_REPO").unwrap_or_else(|_| "rahulvramesh/letmedive".into())
}

/// Whether this copy can update itself: it runs from Letmedive.app, and the
/// person didn't turn updates off.
pub fn enabled() -> bool {
    permissions::bundle_path().is_some()
        && !matches!(
            std::env::var("LETMEDIVE_UPDATES").as_deref(),
            Ok("0" | "off" | "false")
        )
}

/// `a` is a later version than `b`: "0.10.0" beats "0.9.1", and "v1.2" reads
/// as "1.2.0".
fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        let v = v.trim().trim_start_matches('v');
        let core = v.split(['-', '+']).next().unwrap_or("");
        let mut p: Vec<u64> = core.split('.').map(|n| n.parse().unwrap_or(0)).collect();
        p.resize(3, 0);
        p
    };
    parts(a) > parts(b)
}

/// The latest published release, if it is newer than this app and has the zip.
pub async fn check(http: &reqwest::Client) -> Result<Option<Release>> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", repo());
    let res = http
        .get(&url)
        .header("User-Agent", format!("Letmedive/{VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .with_context(|| format!("couldn't reach {url}"))?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !res.status().is_success() {
        bail!("{url} answered {}", res.status());
    }
    let body: Value = res.json().await.context("the release isn't JSON")?;
    let tag = body["tag_name"].as_str().unwrap_or("");
    let version = tag.trim_start_matches('v').to_string();
    if !newer(&version, VERSION) {
        return Ok(None);
    }
    let zip_url = body["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["name"].as_str() == Some(ASSET))
        .and_then(|a| a["browser_download_url"].as_str());
    let Some(zip_url) = zip_url else {
        // The release workflow is still building it.
        return Ok(None);
    };
    Ok(Some(Release {
        version,
        page: body["html_url"].as_str().unwrap_or("").to_string(),
        zip_url: zip_url.to_string(),
    }))
}

/// Downloads the release's zip into a new temporary folder, calling
/// `progress` with 0 to 1 as it arrives.
pub async fn download(
    http: &reqwest::Client,
    release: &Release,
    mut progress: impl FnMut(f32),
) -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("letmedive-update-{}", release.version));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let res = http
        .get(&release.zip_url)
        .header("User-Agent", format!("Letmedive/{VERSION}"))
        .send()
        .await
        .context("couldn't start the download")?
        .error_for_status()
        .context("the download failed")?;
    let total = res.content_length().unwrap_or(0);
    let mut got = 0u64;
    let mut bytes = Vec::with_capacity(total as usize);
    let mut stream = res.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("the download stopped")?;
        got += chunk.len() as u64;
        bytes.extend_from_slice(&chunk);
        if total > 0 {
            progress(got as f32 / total as f32);
        }
    }
    let zip = dir.join(ASSET);
    std::fs::write(&zip, bytes)?;
    Ok(zip)
}

fn run(cmd: &mut Command) -> Result<String> {
    let out = cmd.output().with_context(|| format!("running {cmd:?}"))?;
    if !out.status.success() {
        bail!(
            "{:?} failed: {}",
            cmd.get_program(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn plist_value(app: &Path, key: &str) -> Result<String> {
    run(Command::new("plutil")
        .args(["-extract", key, "raw"])
        .arg(app.join("Contents/Info.plist")))
}

/// Unzips the download and checks it is a validly signed Letmedive of the
/// expected version. Returns the new app.
pub fn unpack(zip: &Path, release: &Release) -> Result<PathBuf> {
    let dir = zip.parent().context("no folder")?.join("unpacked");
    let _ = std::fs::remove_dir_all(&dir);
    run(Command::new("ditto").args(["-x", "-k"]).arg(zip).arg(&dir))?;
    let app = dir.join("Letmedive.app");
    run(Command::new("codesign")
        .args(["--verify", "--strict", "--deep"])
        .arg(&app))
    .context("the download's signature is broken")?;
    let current = permissions::bundle_path().context("not running from Letmedive.app")?;
    let id = plist_value(&app, "CFBundleIdentifier")?;
    if id != plist_value(&current, "CFBundleIdentifier")? {
        bail!("the download is a different app ({id})");
    }
    let version = plist_value(&app, "CFBundleShortVersionString")?;
    if version != release.version {
        bail!("the download is version {version}, not {}", release.version);
    }
    Ok(app)
}

/// Whether the folder holding Letmedive.app takes new files, so the swap
/// can work.
pub fn can_replace() -> Result<()> {
    let app = permissions::bundle_path().context("not running from Letmedive.app")?;
    let folder = app.parent().context("no folder")?;
    let probe = folder.join(".letmedive-update-check");
    std::fs::write(&probe, b"").with_context(|| {
        format!(
            "Letmedive can't write to {}. Move it to Applications, then try again.",
            folder.display()
        )
    })?;
    let _ = std::fs::remove_file(probe);
    Ok(())
}

/// Starts a helper that waits for this process to quit, puts the new app in
/// place of the old one (restoring the old one if that fails), and opens it.
/// The caller quits right after.
pub fn swap_and_relaunch(new_app: &Path) -> Result<()> {
    let app = permissions::bundle_path().context("not running from Letmedive.app")?;
    let old = new_app.with_file_name("Letmedive-old.app");
    let script = r#"
pid=$1 app=$2 new=$3 old=$4
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
rm -rf "$old"
if mv "$app" "$old" && mv "$new" "$app"; then
  rm -rf "$old"
else
  [ -e "$app" ] || mv "$old" "$app"
fi
open "$app"
"#;
    Command::new("/bin/sh")
        .args(["-c", script, "letmedive-update"])
        .arg(std::process::id().to_string())
        .arg(&app)
        .arg(new_app)
        .arg(&old)
        .spawn()
        .context("couldn't start the installer")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn compares_versions_by_number() {
        assert!(newer("0.10.0", "0.9.1"));
        assert!(newer("v1.2", "1.1.9"));
        assert!(newer("0.2.1", "0.2.0"));
        assert!(!newer("0.2.0", "0.2.0"));
        assert!(!newer("0.1.9", "0.2.0"));
        assert!(!newer("1.0.0-rc1", "1.0.0"));
    }
}
