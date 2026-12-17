//! Origin-gated `wa-media://` custom URI scheme handler for in-memory video
//! offloading, `ffmpeg` transcoding, and incoming-call avatar notifications.

use http::header::{ACCESS_CONTROL_ALLOW_ORIGIN, CONTENT_TYPE};
use http::{Method, Request, Response, StatusCode};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use time::OffsetDateTime;
use time::macros::format_description;
use whatsapp_core::downloads::apply_secure_file_permissions;
use whatsapp_core::media::{
    MediaEndpoint, MediaTranscodeOptions, parse_caller_payload, sha256_hex, validate_scheme_request,
};
use wry::RequestAsyncResponder;

/// Incoming call metadata forwarded from `wa-media://caller` to the main event loop.
#[derive(Debug, Clone)]
pub struct IncomingCallNotice {
    /// Caller display name.
    pub caller_name: String,
    /// Video vs voice call flag.
    pub is_video: bool,
    /// Saved avatar PNG/JPEG path (if present).
    pub avatar_path: Option<PathBuf>,
}

/// Handles an asynchronous `wa-media://` request on a worker thread.
pub fn handle_wa_media_request<F>(
    request: Request<Vec<u8>>,
    responder: RequestAsyncResponder,
    cache_dir: PathBuf,
    on_incoming_call: F,
) where
    F: FnOnce(IncomingCallNotice) + Send + 'static,
{
    std::thread::spawn(move || {
        let initiator = request
            .headers()
            .get("origin")
            .or_else(|| request.headers().get("referer"))
            .and_then(|v| v.to_str().ok());

        let uri = request.uri().to_string();
        let endpoint = match validate_scheme_request(&uri, initiator) {
            Ok(ep) => ep,
            Err(_) => {
                let resp = Response::builder()
                    .status(StatusCode::FORBIDDEN)
                    .header(CONTENT_TYPE, "text/plain")
                    .body(b"Forbidden".to_vec())
                    .unwrap_or_default();
                responder.respond(resp);
                return;
            }
        };

        if request.method() == Method::OPTIONS {
            let origin_hdr = initiator.unwrap_or("https://web.whatsapp.com");
            let resp = Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "text/plain")
                .header(ACCESS_CONTROL_ALLOW_ORIGIN, origin_hdr)
                .body(b"OK".to_vec())
                .unwrap_or_default();
            responder.respond(resp);
            return;
        }

        let body = request.body();
        match endpoint {
            MediaEndpoint::Transcode => handle_transcode(body, &cache_dir, responder),
            MediaEndpoint::Play => handle_play(body, &cache_dir, responder),
            MediaEndpoint::Caller => handle_caller(body, &cache_dir, responder, on_incoming_call),
        }
    });
}

fn handle_transcode(data: &[u8], cache_dir: &Path, responder: RequestAsyncResponder) {
    if data.is_empty() {
        let resp = Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .body(Vec::new())
            .unwrap_or_default();
        responder.respond(resp);
        return;
    }

    let transcode_dir = cache_dir.join("transcoded_media");
    let _ = fs::create_dir_all(&transcode_dir);

    let hash = sha256_hex(data);
    let cached_webm = transcode_dir.join(format!("{hash}.webm"));

    if !cached_webm.exists() || fs::metadata(&cached_webm).map(|m| m.len()).unwrap_or(0) == 0 {
        let in_path = transcode_dir.join(format!("{hash}_in.mp4"));
        if fs::write(&in_path, data).is_ok() {
            let opts = MediaTranscodeOptions::default();
            let bitrate = format!("{}k", opts.video_bitrate_kbps);
            let mut ok = false;

            if opts.hardware_acceleration
                && let Ok(status) = Command::new("ffmpeg")
                    .args([
                        "-y",
                        "-vaapi_device",
                        "/dev/dri/renderD128",
                        "-i",
                        &in_path.to_string_lossy(),
                        "-vf",
                        "format=nv12,hwupload",
                        "-c:v",
                        "vp9_vaapi",
                        "-b:v",
                        &bitrate,
                        "-c:a",
                        "libopus",
                        &cached_webm.to_string_lossy(),
                    ])
                    .status()
            {
                ok = status.success()
                    && fs::metadata(&cached_webm)
                        .map(|m| m.len() > 0)
                        .unwrap_or(false);
            }

            if !ok {
                let cpu_used = opts.cpu_used.to_string();
                let _ = Command::new("ffmpeg")
                    .args([
                        "-y",
                        "-i",
                        &in_path.to_string_lossy(),
                        "-c:v",
                        "libvpx",
                        "-deadline",
                        "realtime",
                        "-cpu-used",
                        &cpu_used,
                        "-b:v",
                        &bitrate,
                        "-c:a",
                        "libopus",
                        &cached_webm.to_string_lossy(),
                    ])
                    .status();
            }

            let _ = fs::remove_file(&in_path);
        }
    }

    if let Ok(webm_bytes) = fs::read(&cached_webm)
        && !webm_bytes.is_empty()
    {
        let resp = Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "video/webm")
            .header(ACCESS_CONTROL_ALLOW_ORIGIN, "https://web.whatsapp.com")
            .body(webm_bytes)
            .unwrap_or_default();
        responder.respond(resp);
    } else {
        let resp = Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .body(Vec::new())
            .unwrap_or_default();
        responder.respond(resp);
    }
}

fn handle_play(data: &[u8], cache_dir: &Path, responder: RequestAsyncResponder) {
    if !data.is_empty() {
        let temp_dir = cache_dir.join("temp_media");
        let _ = fs::create_dir_all(&temp_dir);
        let fmt = format_description!("[year][month][day]_[hour][minute][second]");
        let stamp = OffsetDateTime::now_utc()
            .format(&fmt)
            .unwrap_or_else(|_| "00000000_000000".into());
        let file_path = temp_dir.join(format!("WhatsApp_Video_{stamp}.mp4"));
        if fs::write(&file_path, data).is_ok() {
            let _ = apply_secure_file_permissions(&file_path);
            let _ = play_media_file(&file_path);
        }
    }
    let resp = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/plain")
        .body(b"OK".to_vec())
        .unwrap_or_default();
    responder.respond(resp);
}

fn handle_caller<F>(
    data: &[u8],
    cache_dir: &Path,
    responder: RequestAsyncResponder,
    on_incoming_call: F,
) where
    F: FnOnce(IncomingCallNotice),
{
    if let Ok(info) = parse_caller_payload(data) {
        let avatar_path = info.avatar_bytes.and_then(|bytes| {
            let dir = cache_dir.join("avatars");
            let _ = fs::create_dir_all(&dir);
            let ts = OffsetDateTime::now_utc().unix_timestamp_nanos();
            let path = dir.join(format!("caller_{ts}.png"));
            fs::write(&path, bytes).ok()?;
            let _ = apply_secure_file_permissions(&path);
            Some(path)
        });
        on_incoming_call(IncomingCallNotice {
            caller_name: info.name,
            is_video: info.is_video,
            avatar_path,
        });
    } else {
        on_incoming_call(IncomingCallNotice {
            caller_name: "WhatsApp Contact".to_owned(),
            is_video: false,
            avatar_path: None,
        });
    }

    let resp = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/plain")
        .body(b"OK".to_vec())
        .unwrap_or_default();
    responder.respond(resp);
}

/// Opens `file_path` in `mpv`, `vlc`, or the desktop default media player.
pub fn play_media_file(file_path: &Path) -> bool {
    if !file_path.exists() {
        return false;
    }
    if Command::new("mpv")
        .args([
            "--title=WhatsApp Media",
            "--geometry=65%x65%",
            "--autofit=75%",
            "--force-window=immediate",
            "--keep-open=yes",
        ])
        .arg(file_path)
        .spawn()
        .is_ok()
    {
        return true;
    }
    if Command::new("vlc").arg(file_path).spawn().is_ok() {
        return true;
    }
    open::that_detached(file_path).is_ok()
}
