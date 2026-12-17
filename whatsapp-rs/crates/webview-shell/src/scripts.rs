//! Embedded JavaScript payloads injected into `WhatsApp` Web for WebGL NPOT
//! safety, WebRTC LAN candidate filtering, popout call teardown, MPRIS hooks,
//! theme synchronization, chat export, and media gallery scanning.

/// Initialization and optimization script matching `WebPage::injectClientScripts()`.
pub const CLIENT_INIT_SCRIPT: &str = r#"
(function() {
    if (window.__whatsapp_desktop_injected) return;
    window.__whatsapp_desktop_injected = true;

    try {
        if (navigator.storage && navigator.storage.persist) {
            navigator.storage.persist = function() {
                return Promise.resolve(true);
            };
        }
    } catch(e) {}

    // 1. Stable viewport CSS
    const style = document.createElement('style');
    style.id = 'whatsapp-desktop-styles';
    style.textContent = `
        html, body, #app {
            width: 100% !important;
            height: 100% !important;
            margin: 0 !important;
            padding: 0 !important;
        }
        * { cursor: default; }
        input, textarea, [contenteditable="true"] { cursor: text !important; }
        button, a, [role="button"], [data-tab], [data-testid*="button"] { cursor: pointer !important; }
        .wa-native-mpv-btn:hover { background-color: #20BA5C !important; }
    `;
    if (document.head) {
        document.head.appendChild(style);
    }

    // 2. WebGL NPOT and video frame safety shims
    try {
        function patchGL(gl) {
            if (!gl || gl.__patched_wa) return;
            gl.__patched_wa = true;

            const origTexParameteri = gl.texParameteri;
            gl.texParameteri = function(target, pname, param) {
                if (target === gl.TEXTURE_2D) {
                    if (pname === gl.TEXTURE_WRAP_S || pname === gl.TEXTURE_WRAP_T) {
                        param = gl.CLAMP_TO_EDGE;
                    }
                    if (pname === gl.TEXTURE_MIN_FILTER) {
                        if (param === gl.NEAREST_MIPMAP_NEAREST ||
                            param === gl.LINEAR_MIPMAP_NEAREST ||
                            param === gl.NEAREST_MIPMAP_LINEAR ||
                            param === gl.LINEAR_MIPMAP_LINEAR) {
                            param = gl.LINEAR;
                        }
                    }
                }
                return origTexParameteri.call(this, target, pname, param);
            };

            const origTexImage2D = gl.texImage2D;
            gl.texImage2D = function(...args) {
                for (let i = 0; i < args.length; i++) {
                    const item = args[i];
                    if (item instanceof HTMLVideoElement) {
                        if (item.videoWidth === 0 || item.videoHeight === 0 || item.readyState < 2) {
                            return;
                        }
                        origTexParameteri.call(this, gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
                        origTexParameteri.call(this, gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
                        origTexParameteri.call(this, gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
                        origTexParameteri.call(this, gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
                    }
                }
                try { return origTexImage2D.apply(this, args); } catch(e) {}
            };

            const origTexSubImage2D = gl.texSubImage2D;
            gl.texSubImage2D = function(...args) {
                for (let i = 0; i < args.length; i++) {
                    const item = args[i];
                    if (item instanceof HTMLVideoElement) {
                        if (item.videoWidth === 0 || item.videoHeight === 0 || item.readyState < 2) {
                            return;
                        }
                    }
                }
                try { return origTexSubImage2D.apply(this, args); } catch(e) {}
            };
        }

        const origGetContext = HTMLCanvasElement.prototype.getContext;
        HTMLCanvasElement.prototype.getContext = function(type, ...args) {
            const ctx = origGetContext.call(this, type, ...args);
            if (ctx && (type === 'webgl' || type === 'experimental-webgl' || type === 'webgl2')) {
                patchGL(ctx);
            }
            return ctx;
        };
    } catch(e) {}

    // 3. WebRTC LAN IP leak guard (relay / public-only ICE filter) + fast popout teardown
    if (window.RTCPeerConnection) {
        const OrigPC = window.RTCPeerConnection;
        const isPrivateCandidate = (candStr) => {
            if (!candStr) return false;
            return /\b(10\.\d+\.\d+\.\d+|192\.168\.\d+\.\d+|172\.(1[6-9]|2\d|3[01])\.\d+\.\d+|127\.\d+\.\d+\.\d+|fe80::|fc00:|fd[0-9a-f]{2}:)\b/i.test(candStr)
                && /\btyp host\b/i.test(candStr);
        };
        window.RTCPeerConnection = function(config, ...rest) {
            const safeConfig = Object.assign({}, config || {});
            const pc = new OrigPC(safeConfig, ...rest);

            const origAddEventListener = pc.addEventListener.bind(pc);
            pc.addEventListener = function(type, listener, options) {
                if (type === 'icecandidate' && typeof listener === 'function') {
                    return origAddEventListener(type, function(ev) {
                        if (ev && ev.candidate && isPrivateCandidate(ev.candidate.candidate)) {
                            return;
                        }
                        return listener.call(this, ev);
                    }, options);
                }
                return origAddEventListener(type, listener, options);
            };

            const closeIfPopout = () => {
                if (window.location.href.includes('/call/popout') || window.opener) {
                    try {
                        document.body.style.visibility = 'hidden';
                        window.close();
                    } catch(e) {}
                }
            };
            origAddEventListener('iceconnectionstatechange', () => {
                if (pc.iceConnectionState === 'closed' || pc.iceConnectionState === 'disconnected') {
                    closeIfPopout();
                }
            });
            origAddEventListener('connectionstatechange', () => {
                if (pc.connectionState === 'closed') {
                    closeIfPopout();
                }
            });
            origAddEventListener('signalingstatechange', () => {
                if (pc.signalingState === 'closed') {
                    closeIfPopout();
                }
            });
            return pc;
        };
        window.RTCPeerConnection.prototype = OrigPC.prototype;
    }

    // 4. Fast Popout Hangup Listener
    if (window.location.href.includes('/call/popout') || window.opener) {
        document.addEventListener('click', function(e) {
            const btn = e.target.closest('button[data-testid*="hangup"], button[data-testid*="call-end"], button[aria-label*="End call"], button[aria-label*="Hang up"], button[title*="End call"], button[title*="Hang up"]');
            if (btn) {
                setTimeout(() => {
                    try {
                        document.body.style.visibility = 'hidden';
                        window.close();
                    } catch(err) {}
                }, 50);
            }
        }, true);

        window.addEventListener('pagehide', function() {
            try {
                document.body.style.visibility = 'hidden';
                window.close();
            } catch(err) {}
        });
    }

    // 5. Media playback hooks for MPRIS2
    document.addEventListener('play', function(e) {
        if (e.target && (e.target.tagName === 'AUDIO' || e.target.tagName === 'VIDEO')) {
            if (window.ipc) window.ipc.postMessage(JSON.stringify({ type: 'mediaState', playing: true }));
        }
    }, true);

    document.addEventListener('pause', function(e) {
        if (e.target && (e.target.tagName === 'AUDIO' || e.target.tagName === 'VIDEO')) {
            if (window.ipc) window.ipc.postMessage(JSON.stringify({ type: 'mediaState', playing: false }));
        }
    }, true);
})();
"#;

/// Script returning a theme-sync snippet for `WhatsApp` Web.
#[must_use]
pub fn theme_sync_script(dark: bool) -> String {
    let theme_json = if dark { "'\"dark\"'" } else { "'\"light\"'" };
    let is_dark = if dark { "true" } else { "false" };
    format!(
        r"(function() {{
            const isDark = {is_dark};
            const targetTheme = {theme_json};
            window.__wa_target_dark = isDark;
            const syncTheme = function() {{
                try {{
                    if (document.documentElement) {{
                        document.documentElement.style.colorScheme = isDark ? 'dark' : 'light';
                    }}
                    if (document.body && document.body.classList.contains('dark') !== isDark) {{
                        document.body.classList.toggle('dark', isDark);
                    }}
                }} catch(e) {{}}
            }};
            try {{
                if (window.localStorage) {{
                    localStorage.setItem('theme', targetTheme);
                    window.dispatchEvent(new Event('storage'));
                }}
            }} catch(e) {{}}
            syncTheme();
            if (document.body && !window.__wa_theme_observer) {{
                window.__wa_theme_observer = new MutationObserver(() => {{
                    const desired = Boolean(window.__wa_target_dark);
                    if (document.body && document.body.classList.contains('dark') !== desired) {{
                        document.body.classList.toggle('dark', desired);
                    }}
                }});
                window.__wa_theme_observer.observe(document.body, {{ attributes: true, attributeFilter: ['class'] }});
            }}
        }})();"
    )
}

/// Triggers New Chat inside `WhatsApp` Web.
pub const NEW_CHAT_SCRIPT: &str = r#"(function() {
    const btn = document.querySelector('[data-testid="chat"], [aria-label="New chat"], [data-icon="chat"]');
    if (btn) { btn.click(); }
    else { document.dispatchEvent(new KeyboardEvent('keydown', { key: 'n', code: 'KeyN', ctrlKey: true, altKey: true, bubbles: true })); }
})();"#;

/// Focuses the search bar inside `WhatsApp` Web.
pub const SEARCH_SCRIPT: &str = r#"(function() {
    const el = document.querySelector('[data-testid="chat-list-search"], div[contenteditable="true"][data-tab="3"]');
    if (el) { el.focus(); }
    else { document.dispatchEvent(new KeyboardEvent('keydown', { key: '/', code: 'Slash', ctrlKey: true, bubbles: true })); }
})();"#;

/// Jumps to the previous chat.
pub const PREV_CHAT_SCRIPT: &str = "document.dispatchEvent(new KeyboardEvent('keydown', { key: '[', code: 'BracketLeft', ctrlKey: true, shiftKey: true, bubbles: true }));";

/// Jumps to the next chat.
pub const NEXT_CHAT_SCRIPT: &str = "document.dispatchEvent(new KeyboardEvent('keydown', { key: ']', code: 'BracketRight', ctrlKey: true, shiftKey: true, bubbles: true }));";

/// Toggles active audio/video playback for MPRIS2 Play/Pause.
pub const TOGGLE_MEDIA_SCRIPT: &str = r"(function() {
    const mediaList = document.querySelectorAll('audio, video');
    for (let i = 0; i < mediaList.length; i++) {
        if (!mediaList[i].paused) {
            mediaList[i].pause();
            return;
        }
    }
    if (mediaList.length > 0) {
        mediaList[mediaList.length - 1].play();
    }
})();";

/// Extracts messages from the active chat for CSV export and forwards via `window.ipc`.
pub const EXPORT_CHAT_IPC_SCRIPT: &str = r#"(() => {
    const messages = [];
    document.querySelectorAll('[data-id]').forEach(msg => {
        let sender = 'Unknown';
        let time = '';
        let content = '';
        const meta = msg.getAttribute('data-pre-plain-text');
        if (meta) {
            const cleanMeta = meta.replace(/^\[/, '').replace(/\]\s*$/, '');
            const parts = cleanMeta.split('] ');
            if (parts.length >= 2) {
                time = parts[0];
                sender = parts[1].replace(/:$/, '').trim();
            } else {
                time = cleanMeta;
            }
        }
        if (sender === 'Unknown') {
            if (msg.classList.contains('message-out') || msg.closest('.message-out')) sender = 'Me';
            else if (msg.classList.contains('message-in') || msg.closest('.message-in')) sender = 'Contact';
        }
        const textElem = msg.querySelector('.selectable-text, [data-testid="conversation-text"], span.selectable-text');
        if (textElem) content = textElem.innerText;
        else if (msg.querySelector('[data-icon*="call"]')) content = '[Call Event]';
        else if (msg.querySelector('[data-testid*="image"]')) content = '[Image Attachment]';
        else if (msg.querySelector('[data-testid*="video"]')) content = '[Video Attachment]';
        else if (msg.querySelector('[data-testid*="audio"]')) content = '[Voice Message]';
        else if (msg.querySelector('[data-testid*="document"]')) content = '[Document File]';
        if (content.length > 0 || time.length > 0) {
            messages.push({ timestamp: time, sender: sender, content: content });
        }
    });
    if (window.ipc) {
        window.ipc.postMessage(JSON.stringify({ type: 'exportChat', messages: messages }));
    }
})();"#;

/// Scans visible media items in the active chat and forwards via `window.ipc`.
pub const SCAN_GALLERY_IPC_SCRIPT: &str = r#"(() => {
    try {
        const mediaElements = [];
        const selectors = [
            'img[src*="mmg.whatsapp.net"]',
            'img[src*="pps.whatsapp.net"]',
            'img[src^="blob:"]',
            'video[src]',
            'video source[src]',
            '[data-testid*="image"] img',
            '[data-testid*="video"] video'
        ];
        selectors.forEach(selector => {
            document.querySelectorAll(selector).forEach(el => {
                const src = el.src || el.getAttribute('src');
                if (src && !src.includes('emoji') && !src.includes('data:image/svg')) {
                    mediaElements.push(src);
                }
            });
        });
        if (window.ipc) {
            window.ipc.postMessage(JSON.stringify({ type: 'galleryItems', urls: [...new Set(mediaElements)] }));
        }
    } catch (e) {}
})();"#;
