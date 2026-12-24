//! Approved, content-pinned frontend assets for an isolated AppWindow origin.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use simoder_core::{Digest, Sha256};
use wry::http::{Response, StatusCode};

const MAX_BUNDLE_BYTES: u64 = 16 * 1024 * 1024;
const MARKER: &str = "/* simoder-inspector-sha256:";
const POLICY: &str = "default-src 'none'; script-src 'self'; \
    style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; \
    worker-src 'none'; frame-src 'none'; connect-src 'none'; \
    frame-ancestors http://simoder.localhost; base-uri 'none'; form-action 'none'";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assets {
    files: BTreeMap<String, String>,
}

/// Immutable assets and the exact Dev UI script that authorized them.
pub(super) struct Bundle {
    assets: Assets,
    script_digest: String,
}

impl Bundle {
    /// Open a bounded bundle matching the digest embedded in the approved script bytes.
    pub(super) fn load(mod_id: &str) -> Result<Self, String> {
        let (path, script, script_digest) = crate::win32_dev_ui::inspector_bundle_source(mod_id)?;
        let digest = script
            .lines()
            .next()
            .and_then(|line| line.strip_prefix(MARKER))
            .and_then(|line| line.strip_suffix(" */"))
            .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or("The approved Dev UI has no Inspector bundle pin")?;
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(|error| error.to_string())?
            .take(MAX_BUNDLE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MAX_BUNDLE_BYTES
            || format!("{:x}", Sha256::digest(&bytes)) != digest
        {
            return Err("The Web Inspector bundle does not match the approved digest".into());
        }
        let assets = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        Ok(Self {
            assets,
            script_digest,
        })
    }

    /// Check that the mounted frontend still belongs to the exact approved source.
    pub(super) fn is_current(&self, mod_id: &str) -> bool {
        crate::win32_dev_ui::inspector_bundle_source(mod_id)
            .is_ok_and(|(_, _, digest)| digest == self.script_digest)
    }

    /// Serve only known assets from the pinned immutable bundle and keep the frontend offline.
    pub(super) fn respond(&self, path: &str) -> Response<Vec<u8>> {
        let path = path.trim_start_matches('/');
        if !path.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        }) {
            return response(StatusCode::NOT_FOUND, "text/plain", Vec::new());
        }
        let mime = match path.rsplit_once('.').map(|(_, ext)| ext) {
            Some("html") => "text/html; charset=utf-8",
            Some("js") => "text/javascript; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            Some("png") => "image/png",
            Some("svg") => "image/svg+xml",
            Some("gif") => "image/gif",
            Some("cur") => "image/x-icon",
            Some("json") => "application/json",
            _ => return response(StatusCode::NOT_FOUND, "text/plain", Vec::new()),
        };
        match self
            .assets
            .files
            .get(path)
            .and_then(|data| STANDARD.decode(data).ok())
        {
            Some(bytes) => response(StatusCode::OK, mime, bytes),
            None => response(StatusCode::NOT_FOUND, "text/plain", Vec::new()),
        }
    }
}

pub(super) fn response(status: StatusCode, mime: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Cache-Control", "no-store")
        .header("Content-Security-Policy", POLICY)
        .header("X-Content-Type-Options", "nosniff")
        .body(body)
        .unwrap_or_default()
}
