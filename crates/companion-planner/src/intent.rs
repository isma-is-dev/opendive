//! Deterministic intent router (level 0 fast path).
//!
//! Common commands are resolved with regexes and string matching in
//! microseconds, without invoking any model. Anything ambiguous or multi-step
//! returns `None` and goes to the planner. The router never executes anything:
//! it only classifies the user's utterance into a [`DirectIntent`].

use companion_protocol::SearchEngine;
use companion_security::normalize_utterance;
use regex::Regex;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownFolder {
    Downloads,
    Documents,
    Desktop,
    Pictures,
    Music,
}

impl KnownFolder {
    pub fn subdir(&self) -> &'static str {
        match self {
            Self::Downloads => "Downloads",
            Self::Documents => "Documents",
            Self::Desktop => "Desktop",
            Self::Pictures => "Pictures",
            Self::Music => "Music",
        }
    }

    pub fn from_alias(raw: &str) -> Option<Self> {
        let folded = normalize_utterance(raw);
        match folded.as_str() {
            "descargas" | "downloads" | "download" | "carpeta de descargas" => {
                Some(Self::Downloads)
            }
            "documentos" | "documents" | "mis documentos" | "carpeta de documentos" => {
                Some(Self::Documents)
            }
            "escritorio" | "desktop" | "carpeta del escritorio" => Some(Self::Desktop),
            "imagenes" | "imagen" | "fotos" | "pictures" | "photos" | "carpeta de imagenes" => {
                Some(Self::Pictures)
            }
            "musica" | "music" | "carpeta de musica" => Some(Self::Music),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchDirectory {
    Known(KnownFolder),
    Path(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectIntent {
    OpenApplication {
        name: String,
    },
    /// Open a known website or explicit URL in the default browser.
    OpenWebsite {
        url: String,
    },
    SearchWeb {
        engine: SearchEngine,
        query: String,
    },
    OpenKnownFolder {
        folder: KnownFolder,
    },
    SearchFiles {
        query: String,
        directory: Option<SearchDirectory>,
    },
    ListWindows,
    ListProcesses,
    ReadSystemInfo,
    ReadClipboard,
    ReadScreen,
    MaximizeActiveWindow,
    MinimizeActiveWindow,
    /// Resize/move the active window. `None` fields are chosen by the runtime
    /// (e.g. centered 1024x720 on the active monitor).
    MoveActiveWindow {
        x: Option<i32>,
        y: Option<i32>,
        width: Option<i32>,
        height: Option<i32>,
    },
    FocusWindow {
        title_query: String,
    },
    /// Focus a uniquely named control without invoking it or entering text.
    FocusControl {
        role: &'static str,
        label: String,
    },
    /// Only exact, known navigation commands can produce a chord.
    Navigate {
        keys: Vec<String>,
        browser_only: bool,
    },
    /// Move the visible mouse pointer to physical screen coordinates.
    MovePointer {
        x: i32,
        y: i32,
    },
}

impl DirectIntent {
    pub fn label(&self) -> &'static str {
        match self {
            Self::OpenApplication { .. } => "open_application",
            Self::OpenWebsite { .. } => "open_website",
            Self::SearchWeb { .. } => "search_web",
            Self::OpenKnownFolder { .. } => "open_known_folder",
            Self::SearchFiles { .. } => "search_files",
            Self::ListWindows => "list_windows",
            Self::ListProcesses => "list_processes",
            Self::ReadSystemInfo => "read_system_info",
            Self::ReadClipboard => "read_clipboard",
            Self::ReadScreen => "read_screen",
            Self::MaximizeActiveWindow => "maximize_active_window",
            Self::MinimizeActiveWindow => "minimize_active_window",
            Self::MoveActiveWindow { .. } => "move_active_window",
            Self::FocusWindow { .. } => "focus_window",
            Self::FocusControl { .. } => "focus_control",
            Self::Navigate { .. } => "navigate",
            Self::MovePointer { .. } => "move_pointer",
        }
    }
}

/// Heuristic used by voice/chat front doors to decide whether an utterance is
/// a desktop action that should run through the Live agent instead of plain
/// chat. Deterministic intents always count; otherwise common imperative verbs
/// or screen-state questions do.
pub fn is_desktop_action_request(text: &str) -> bool {
    if IntentRouter::parse_plan(text).is_some() {
        return true;
    }
    let folded = normalize_utterance(text);
    if folded.is_empty() {
        return false;
    }
    const ACTION_VERBS: &[&str] = &[
        "abre",
        "abreme",
        "abrir",
        "open",
        "launch",
        "inicia",
        "arranca",
        "cierra",
        "close",
        "ve a",
        "ve al",
        "vete a",
        "entra",
        "metete",
        "navega",
        "ir a",
        "busca",
        "buscame",
        "buscar",
        "search",
        "find",
        "localiza",
        "encuentra",
        "enfoca",
        "focus",
        "mueve",
        "move",
        "maximiza",
        "minimiza",
        "redimensiona",
        "resize",
        "cambia el tamano",
        "lee",
        "read",
        "lista",
        "list",
        "escribe",
        "write",
        "type",
        "haz clic",
        "haz click",
        "click",
        "pulsa",
        "press",
        "arrastra",
        "drag",
        "desplaza",
        "scroll",
        "selecciona",
        "select",
        "copia",
        "copy",
        "pega",
        "paste",
        "guarda",
        "save",
        "crea",
        "create",
        "borra",
        "elimina",
        "delete",
        "ejecuta",
        "run",
        "organiza",
        "descarga",
        "download",
        "reproduce",
        "play",
        "pausa",
        "pause",
        "sube el volumen",
        "baja el volumen",
        "silencia",
        "mute",
        "toma una captura",
        "screenshot",
        "quita",
        "pon",
        "agrega",
        "anade",
    ];
    if ACTION_VERBS
        .iter()
        .any(|verb| folded == *verb || folded.starts_with(&format!("{verb} ")))
    {
        return true;
    }
    const SCREEN_QUERIES: &[&str] = &[
        "que ventanas tengo",
        "que ventanas hay",
        "what windows",
        "lee la pantalla",
        "lee lo que aparece en pantalla",
        "read the screen",
        "read screen",
        "portapapeles",
        "clipboard",
        "cuanta memoria",
        "system info",
        "que procesos",
        "lista los procesos",
        "list processes",
        "list running processes",
    ];
    SCREEN_QUERIES.iter().any(|p| folded.contains(p))
}

pub struct IntentRouter;

impl IntentRouter {
    /// Only chain exact navigation phrases. Never split URLs, search terms,
    /// arbitrary application names or model output into executable commands.
    pub fn parse_plan(text: &str) -> Option<Vec<DirectIntent>> {
        static JOIN: OnceLock<Regex> = OnceLock::new();
        let join = JOIN.get_or_init(|| {
            Regex::new(r" (?:y luego|y despues|y|luego|despues|and then|and|then) ")
                .expect("valid navigation separator")
        });
        let folded = normalize_utterance(text);
        if let Some(first) = join.find(&folded) {
            if Self::navigation(&folded[..first.start()]).is_some() {
                let mut plan = Vec::with_capacity(4);
                for phrase in join.split(&folded) {
                    if plan.len() == 4 {
                        return None;
                    }
                    plan.push(Self::navigation(phrase)?);
                }
                return Some(plan);
            }
        }
        Self::parse(text).map(|intent| vec![intent])
    }

    fn navigation(folded: &str) -> Option<DirectIntent> {
        let navigation: Option<(&[&str], bool)> = match strip_politeness(folded) {
            "siguiente campo" | "ve al siguiente campo" | "next field" => Some((&["tab"], false)),
            "campo anterior" | "ve al campo anterior" | "previous field" => {
                Some((&["shift", "tab"], false))
            }
            "nueva pestana"
            | "abre una pestana"
            | "abre una nueva pestana"
            | "abre una pestana nueva"
            | "new tab"
            | "open a new tab" => Some((&["ctrl", "t"], true)),
            "siguiente pestana"
            | "pestana siguiente"
            | "ve a la siguiente pestana"
            | "next tab"
            | "switch to the next tab" => Some((&["ctrl", "tab"], true)),
            "pestana anterior"
            | "ve a la pestana anterior"
            | "previous tab"
            | "switch to the previous tab" => Some((&["ctrl", "shift", "tab"], true)),
            "barra de direcciones"
            | "ve a la barra de direcciones"
            | "focus address bar"
            | "address bar" => Some((&["ctrl", "l"], true)),
            "buscar en la pagina" | "busca en esta pagina" | "find on page" | "find in page" => {
                Some((&["ctrl", "f"], true))
            }
            "vuelve atras" | "ir atras" | "ve atras" | "go back" | "go back a page" => {
                Some((&["alt", "left"], true))
            }
            "ve adelante" | "ir adelante" | "go forward" => Some((&["alt", "right"], true)),
            "recarga la pagina"
            | "actualiza la pagina"
            | "reload this page"
            | "reload page"
            | "refresh the page" => Some((&["ctrl", "r"], true)),
            "aumenta el zoom" | "amplia la pagina" | "zoom in" => Some((&["ctrl", "+"], true)),
            "reduce el zoom" | "aleja la pagina" | "zoom out" => Some((&["ctrl", "-"], true)),
            "restablece el zoom" | "restaura el zoom" | "reset zoom" => {
                Some((&["ctrl", "0"], true))
            }
            "baja una pagina"
            | "desplazate hacia abajo"
            | "scroll down"
            | "page down"
            | "scroll down one page" => Some((&["pagedown"], true)),
            "sube una pagina"
            | "desplazate hacia arriba"
            | "scroll up"
            | "page up"
            | "scroll up one page" => Some((&["pageup"], true)),
            "ve al principio de la pagina" | "scroll to the top" => Some((&["ctrl", "home"], true)),
            "ve al final de la pagina" | "scroll to the bottom" => Some((&["ctrl", "end"], true)),
            _ => None,
        };
        navigation.map(|(keys, browser_only)| DirectIntent::Navigate {
            keys: keys.iter().map(|key| (*key).to_string()).collect(),
            browser_only,
        })
    }

    /// Try to resolve an utterance deterministically. Returns `None` when the
    /// command is complex, ambiguous or not a direct command.
    pub fn parse(text: &str) -> Option<DirectIntent> {
        // Preserve case and punctuation in search terms, including C++ and C#.
        // A compound objective must reach the planner intact, never fall
        // through to a local file search or a partial app launch.
        if let Some(prefix) = web_prefix().captures(text.trim()) {
            let query = text.trim()[prefix.get(0)?.end()..].trim();
            let provider = prefix
                .get(1)
                .or_else(|| prefix.get(2))
                .map(|m| m.as_str().to_ascii_lowercase());
            let engine = match provider.as_deref() {
                Some("duckduckgo") => SearchEngine::DuckDuckGo,
                Some("bing") => SearchEngine::Bing,
                _ => SearchEngine::Google,
            };
            if query.is_empty()
                || query.contains([';', '\n', '\r'])
                || web_followup().is_match(&normalize_utterance(query))
            {
                return None;
            }
            return Some(DirectIntent::SearchWeb {
                engine,
                query: query.to_string(),
            });
        }
        let clean = clean_utterance(text);
        if clean.is_empty() {
            return None;
        }
        let folded = normalize_utterance(&clean);
        if let Some(navigation) = Self::navigation(&folded) {
            return Some(navigation);
        }
        let phrase = strip_politeness(&folded);
        for (prefix, role) in [
            ("enfoca el campo ", "Edit"),
            ("ve al campo ", "Edit"),
            ("enfoca el boton ", "Button"),
            ("ve al boton ", "Button"),
            ("enfoca el enlace ", "Hyperlink"),
            ("ve al enlace ", "Hyperlink"),
            ("focus field ", "Edit"),
            ("focus the field ", "Edit"),
            ("focus button ", "Button"),
            ("focus the button ", "Button"),
            ("focus link ", "Hyperlink"),
            ("focus the link ", "Hyperlink"),
        ] {
            if let Some(label) = phrase.strip_prefix(prefix) {
                if label.is_empty() || label.chars().count() > 100 {
                    return None;
                }
                return Some(DirectIntent::FocusControl {
                    role,
                    label: label.to_string(),
                });
            }
        }
        // A bare known website name or URL ("LinkedIn", "infojobs.net",
        // "https://...") is an open-website request in this assistant.
        if let Some(url) = resolve_website(&clean) {
            return Some(DirectIntent::OpenWebsite { url });
        }

        // --- Exact single-purpose commands -------------------------------
        if matches!(
            folded.as_str(),
            "que ventanas tengo abiertas"
                | "que ventanas hay abiertas"
                | "lista las ventanas"
                | "listar ventanas"
                | "list windows"
                | "list open windows"
                | "what windows are open"
                | "what windows do i have"
        ) {
            return Some(DirectIntent::ListWindows);
        }
        if matches!(
            folded.as_str(),
            "lee lo que aparece en pantalla"
                | "lee la pantalla"
                | "leeme la pantalla"
                | "que hay en pantalla"
                | "que se ve en pantalla"
                | "read the screen"
                | "read screen"
                | "what is on my screen"
                | "whats on my screen"
        ) {
            return Some(DirectIntent::ReadScreen);
        }
        if matches!(
            folded.as_str(),
            "lista los procesos"
                | "que procesos hay abiertos"
                | "que procesos estan en ejecucion"
                | "list processes"
                | "list running processes"
        ) {
            return Some(DirectIntent::ListProcesses);
        }
        if matches!(
            folded.as_str(),
            "informacion del sistema"
                | "informacion del ordenador"
                | "cuanta memoria tengo"
                | "cuanta memoria ram tengo"
                | "datos del sistema"
                | "system info"
                | "system information"
                | "how much memory do i have"
        ) {
            return Some(DirectIntent::ReadSystemInfo);
        }
        if matches!(
            folded.as_str(),
            "lee el portapapeles"
                | "que tengo en el portapapeles"
                | "que hay en el portapapeles"
                | "read clipboard"
                | "read the clipboard"
                | "whats in my clipboard"
        ) {
            return Some(DirectIntent::ReadClipboard);
        }
        if let Some(intent) = parse_move_pointer(&clean) {
            return Some(intent);
        }
        if matches!(
            folded.as_str(),
            "maximiza la ventana"
                | "maximiza esta ventana"
                | "maximize the window"
                | "maximize this window"
                | "maximize window"
        ) {
            return Some(DirectIntent::MaximizeActiveWindow);
        }
        if matches!(
            folded.as_str(),
            "minimiza la ventana"
                | "minimiza esta ventana"
                | "minimize the window"
                | "minimize this window"
                | "minimize window"
        ) {
            return Some(DirectIntent::MinimizeActiveWindow);
        }
        if matches!(
            folded.as_str(),
            "cambia el tamano de esta ventana"
                | "cambia el tamano de la ventana"
                | "redimensiona esta ventana"
                | "resize this window"
                | "resize the window"
                | "cambia el tamano de esta ventana a 1024x720"
        ) {
            return Some(
                parse_resize(&clean).unwrap_or(DirectIntent::MoveActiveWindow {
                    x: None,
                    y: None,
                    width: None,
                    height: None,
                }),
            );
        }

        // --- Open folder -------------------------------------------------
        // clean_utterance has normalized whitespace. Do not initialize
        // unrelated regexes on the first spoken command.
        if clean.contains("carpeta ") {
            if let Some(caps) = re_open_folder().captures(&clean) {
                let rest = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
                if let Some(folder) = KnownFolder::from_alias(rest) {
                    return Some(DirectIntent::OpenKnownFolder { folder });
                }
            }
        }
        if clean.ends_with(" folder") {
            if let Some(caps) = re_open_folder_en().captures(&clean) {
                let rest = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
                if let Some(folder) = KnownFolder::from_alias(rest) {
                    return Some(DirectIntent::OpenKnownFolder { folder });
                }
            }
        }

        // --- Open website (known site aliases or explicit URL) ----------
        if let Some(caps) = re_open_site().captures(&clean) {
            let target = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            let target = strip_politeness(target);
            if !target.is_empty() && !target.contains(" y ") && !target.contains(" and ") {
                if let Some(url) = resolve_website(target) {
                    return Some(DirectIntent::OpenWebsite { url });
                }
            }
        }

        // --- Open application -------------------------------------------
        if let Some(caps) = re_open_app().captures(&clean) {
            let target = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            let target = strip_politeness(target);
            if !target.is_empty() && !target.contains(" y ") && !target.contains(" and ") {
                if let Some(alias) = known_app_alias(target) {
                    return Some(DirectIntent::OpenApplication { name: alias.into() });
                }
                if looks_like_simple_app_name(target) {
                    return Some(DirectIntent::OpenApplication {
                        name: target.to_string(),
                    });
                }
            }
        }

        // --- Focus window by title ---------------------------------------
        if let Some(caps) = re_focus_window().captures(&clean) {
            let q = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            if !q.is_empty() {
                return Some(DirectIntent::FocusWindow {
                    title_query: q.trim_matches('"').to_string(),
                });
            }
        }

        // --- Resize with explicit dimensions -----------------------------
        if let Some(caps) = re_resize_with_dims().captures(&clean) {
            let w: i32 = caps.get(1)?.as_str().parse().ok()?;
            let h: i32 = caps.get(2)?.as_str().parse().ok()?;
            if (200..=8000).contains(&w) && (200..=8000).contains(&h) {
                return Some(DirectIntent::MoveActiveWindow {
                    x: None,
                    y: None,
                    width: Some(w),
                    height: Some(h),
                });
            }
        }

        // --- Search files -------------------------------------------------
        if let Some(caps) = re_search_es().captures(&clean) {
            let query = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            let dir_raw = caps.get(2).map(|m| m.as_str().trim()).unwrap_or("");
            if let Some(intent) = build_search(query, Some(dir_raw)) {
                return Some(intent);
            }
        }
        if let Some(caps) = re_search_en().captures(&clean) {
            let query = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            let dir_raw = caps.get(2).map(|m| m.as_str().trim()).unwrap_or("");
            if let Some(intent) = build_search(
                query,
                if dir_raw.is_empty() {
                    None
                } else {
                    Some(dir_raw)
                },
            ) {
                return Some(intent);
            }
        }
        if let Some(caps) = re_search_my_es().captures(&clean) {
            let query = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            if !query.is_empty() && !query.contains(" en ") && !mentions_web(query) {
                return Some(DirectIntent::SearchFiles {
                    query: query.to_string(),
                    directory: None,
                });
            }
        }
        if let Some(caps) = re_search_doc_es().captures(&clean) {
            let query = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            if !query.is_empty() && !mentions_web(query) {
                return Some(DirectIntent::SearchFiles {
                    query: query.to_string(),
                    directory: None,
                });
            }
        }
        None
    }
}

fn clean_utterance(text: &str) -> String {
    let trimmed = text.trim();
    let trimmed = trimmed.trim_end_matches(['.', '!', '?', ';', ',', ' ', '¡', '¿']);
    let trimmed = trimmed.trim_start_matches(['¡', '¿', ' ']);
    trimmed
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_politeness(text: &str) -> &str {
    let t = text.trim();
    for suffix in [" por favor", " please", " ahora"] {
        if let Some(stripped) = t.strip_suffix(suffix) {
            return stripped.trim();
        }
    }
    t
}

fn mentions_web(text: &str) -> bool {
    let folded = normalize_utterance(text);
    [
        "informacion",
        "internet",
        "google",
        "la web",
        "online",
        "en linea",
        "noticias",
        "information",
        "news",
    ]
    .iter()
    .any(|w| folded.contains(w))
}

fn known_app_alias(target: &str) -> Option<&'static str> {
    let folded = normalize_utterance(target);
    match folded.as_str() {
        "bloc de notas" | "notepad" | "notas" => Some("notepad"),
        "calculadora" | "calculator" | "calc" => Some("calc"),
        "explorador de archivos"
        | "explorador"
        | "archivos"
        | "file explorer"
        | "files"
        | "explorer"
        | "carpeta de archivos" => Some("explorer"),
        "configuracion" | "ajustes" | "settings" | "preferencias" | "configuracion del sistema" => {
            Some("settings")
        }
        "navegador" | "navegador web" | "browser" | "web browser" => Some("browser"),
        "terminal" | "simbolo del sistema" | "consola" | "cmd" | "command prompt" => Some("cmd"),
        "paint" => Some("paint"),
        "correo" | "mail" => Some("mail"),
        _ => None,
    }
}

/// Known websites that users commonly ask to open by bare name. Returns the
/// canonical URL; unknown names fall through to application launch.
fn known_website_alias(folded: &str) -> Option<&'static str> {
    let key = folded
        .trim()
        .trim_start_matches("www.")
        .trim_end_matches('/');
    match key {
        "infojobs" | "infojobs.net" | "infojobs.es" | "info jobs" => {
            Some("https://www.infojobs.net/")
        }
        "google" | "google.com" | "google.es" => Some("https://www.google.com/"),
        "youtube" | "youtube.com" => Some("https://www.youtube.com/"),
        "github" | "github.com" => Some("https://github.com/"),
        "linkedin" | "linkedin.com" => Some("https://www.linkedin.com/"),
        "gmail" | "gmail.com" => Some("https://mail.google.com/"),
        "outlook" | "outlook.com" | "hotmail" => Some("https://outlook.live.com/mail/"),
        "instagram" | "instagram.com" => Some("https://www.instagram.com/"),
        "facebook" | "facebook.com" => Some("https://www.facebook.com/"),
        "whatsapp" | "whatsapp web" => Some("https://web.whatsapp.com/"),
        "amazon" | "amazon.es" | "amazon.com" => Some("https://www.amazon.es/"),
        "wikipedia" | "wikipedia.org" => Some("https://es.wikipedia.org/"),
        "stackoverflow" | "stackoverflow.com" => Some("https://stackoverflow.com/"),
        "chatgpt" | "chatgpt.com" => Some("https://chatgpt.com/"),
        "opencode" | "opencode.ai" => Some("https://opencode.ai/"),
        "mercadolibre" | "mercadolibre.es" => Some("https://www.mercadolibre.es/"),
        "idealista" | "idealista.com" => Some("https://www.idealista.com/"),
        "milanuncios" | "milanuncios.com" => Some("https://www.milanuncios.com/"),
        "twitter" | "twitter.com" | "x.com" => Some("https://x.com/"),
        _ => None,
    }
}

/// Resolve a website target from a known alias or an explicit URL/domain.
fn resolve_website(target: &str) -> Option<String> {
    let raw = target.trim();
    let lower = raw.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(raw.to_string());
    }
    let folded = normalize_utterance(raw);
    if let Some(url) = known_website_alias(&folded) {
        return Some(url.to_string());
    }
    if !raw.contains(' ') && raw.contains('.') {
        let domain = folded.trim_start_matches("www.");
        let tld = domain.rsplit('.').next().unwrap_or("");
        if tld.len() >= 2
            && tld.chars().all(|c| c.is_ascii_alphabetic())
            && domain
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Some(format!("https://{domain}/"));
        }
    }
    None
}

/// Reject multi-step sentences ("abre el último documento que estaba
/// editando") from being mistaken for application launches.
fn looks_like_simple_app_name(target: &str) -> bool {
    let folded = normalize_utterance(target);
    let words: Vec<&str> = folded.split_whitespace().collect();
    if words.is_empty() || words.len() > 4 {
        return false;
    }
    const REJECT_WORDS: &[&str] = &[
        "que",
        "estaba",
        "editando",
        "ultimo",
        "ultima",
        "last",
        "documento",
        "documentos",
        "archivo",
        "carpeta",
        "carpetas",
        "proyecto",
        "proyectos",
        "informacion",
        "file",
        "folder",
        "document",
        "project",
        "information",
        "busca",
        "buscar",
        "search",
        "hazme",
    ];
    !words.iter().any(|w| REJECT_WORDS.contains(w))
}

fn re_move_pointer() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:(?:mueve|mover|muevelo|desplaza|pon|coloca)\s+(?:el\s+)?(?:rat[oó]n|cursor|puntero)(?:\s+del\s+rat[oó]n)?\s+(?:a|hacia|hasta|en)\s+|(?:move|put)\s+(?:the\s+)?(?:mouse|pointer|cursor)\s+(?:to|at)\s+)(-?\d{1,5})\s*[,; ]\s*(-?\d{1,5})$").expect("valid move_pointer regex")
    })
}

fn parse_move_pointer(clean: &str) -> Option<DirectIntent> {
    // A valid final i32 coordinate necessarily ends with an ASCII digit.
    if !clean.as_bytes().last().is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let caps = re_move_pointer().captures(clean)?;
    let x: i32 = caps.get(1)?.as_str().parse().ok()?;
    let y: i32 = caps.get(2)?.as_str().parse().ok()?;
    if !(-20_000..=20_000).contains(&x) || !(-20_000..=20_000).contains(&y) {
        return None;
    }
    Some(DirectIntent::MovePointer { x, y })
}

fn parse_resize(clean: &str) -> Option<DirectIntent> {
    let caps = re_dims().captures(clean)?;
    let w: i32 = caps.get(1)?.as_str().parse().ok()?;
    let h: i32 = caps.get(2)?.as_str().parse().ok()?;
    Some(DirectIntent::MoveActiveWindow {
        x: None,
        y: None,
        width: Some(w),
        height: Some(h),
    })
}

fn build_search(query: &str, dir_raw: Option<&str>) -> Option<DirectIntent> {
    let query = query.trim().trim_matches('"').trim_matches('\'');
    if query.is_empty() || mentions_web(query) && query_starts_informational(query) {
        return None;
    }
    let directory = match dir_raw {
        None => None,
        Some(raw) => {
            let raw = raw.trim().trim_matches('"').trim_matches('\'');
            if raw.is_empty() {
                None
            } else if let Some(folder) = KnownFolder::from_alias(raw) {
                Some(SearchDirectory::Known(folder))
            } else if raw.contains('/') || raw.contains('\\') || raw.contains(':') {
                Some(SearchDirectory::Path(raw.to_string()))
            } else {
                // Unknown bare word: likely "busca información en la web" or an
                // app name, not a file operation. Let the planner decide.
                return None;
            }
        }
    };
    Some(DirectIntent::SearchFiles {
        query: query.to_string(),
        directory,
    })
}

fn query_starts_informational(query: &str) -> bool {
    let folded = normalize_utterance(query);
    folded.starts_with("informacion")
        || folded.starts_with("noticias")
        || folded.starts_with("information")
        || folded.starts_with("news")
}

fn re_open_folder() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?:abre|abrir|open)\s+(?:la\s+|the\s+)?carpeta\s+(?:de\s+|del\s+|of\s+)?(.+)$",
        )
        .expect("valid regex")
    })
}

fn re_open_folder_en() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^open\s+(?:the\s+|my\s+)?(.+?)\s+folder$").expect("valid regex"))
}

fn re_open_site() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?:abre(?:me)?|abrir|open|ve(?:te)?\s+a(?:l)?|entra(?:r)?(?:\s+(?:en|a))?|m[eé]tete(?:\s+en)?|navega(?:\s+a)?|ir\s+a)\s+(?:(?:la|el|the)\s+)?(?:(?:p[aá]gina|pagina|web|sitio|website|site)\s+(?:web\s+)?(?:de\s+|del\s+|of\s+)?)?(.+)$",
        )
        .expect("valid regex")
    })
}

fn re_open_app() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?:abre(?:me)?|abrir|open|launch|inicia|arranca)\s+(?:la\s+|el\s+|the\s+)?(.+)$",
        )
        .expect("valid regex")
    })
}

fn re_focus_window() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:enfoca|focus)\s+(?:la\s+|the\s+)?ventana\s+(?:de\s+|llamada\s+|titulada\s+)?(.+)$|^focus\s+(?:the\s+)?(.+?)\s+window$").expect("valid regex"))
}

fn re_dims() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(\d{3,4})\s*(?:x|×|por|by)\s*(\d{3,4})").expect("valid regex"))
}

fn re_resize_with_dims() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:cambia(?:r)?\s+el\s+tama[nñ]o\s+de\s+(?:esta|la)\s+ventana|redimensiona(?:r)?\s+(?:esta|la)\s+ventana|resize\s+(?:this|the)\s+window)(?:\s+a\s+|\s+to\s+)?\s*(\d{3,4})\s*(?:x|×|por|by)\s*(\d{3,4})$").expect("valid regex"))
}

/// Only an explicit web destination opts into sending terms to a search
/// engine. "Search for ..." alone may refer to a local file.
fn web_prefix() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?ix)^(?:",
            r"(?:abre\s+(?:el\s+)?navegador|open\s+(?:the\s+)?browser)",
            r"(?:\s*,\s*|\s+)(?:(?:y|and)\s+)?(?:busca|search)",
            r"(?:\s+(?:(?:en|on)\s+)?(google|bing|duckduckgo))?(?:\s+for)?",
            r"|(?:busca|b[uú]scame|buscar)\s+en\s+(?:la\s+web|internet)",
            r"|search\s+(?:the\s+)?web\s+for",
            r"|(?:(?:busca|b[uú]scame|buscar)\s+en|search(?:\s+on)?)\s+",
            r"(google|bing|duckduckgo)(?:\s+for)?",
            r")\s+",
        ))
        .expect("valid web search prefix")
    })
}

fn web_followup() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"\b(?:y|luego|despues|dime|dinos|explica|explicame|resumeme|compara|",
            r"elige|ensename|muestrame|abre|pulsa|compra|reserva|descarga|",
            r"and|then|tell\s+me|explain|summarize|compare|choose|show\s+me|open|buy|book|download)\b",
        ))
        .expect("valid web follow-up")
    })
}

fn re_search_es() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:busca|b[uú]scame|buscar|encuentra|localiza)\s+(?:(?:el|la|los|las|mi|mis)\s+)?(?:(?:archivo|documento|fichero|carpeta)\s+)?(.+?)\s+en\s+(?:la\s+|el\s+|mi\s+)?(.+)$").expect("valid regex")
    })
}

fn re_search_en() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:search|find|locate)\s+(?:for\s+)?(?:(?:the|my|a)\s+)?(?:(?:file|document|folder)\s+)?(.+?)(?:\s+in\s+(?:the\s+|my\s+)?(.+))?$").expect("valid regex")
    })
}

fn re_search_my_es() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:busca|b[uú]scame|encuentra|localiza)\s+mi\s+(.+)$").expect("valid regex")
    })
}

fn re_search_doc_es() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:busca|b[uú]scame|encuentra|localiza)\s+(?:el\s+|la\s+|un\s+|una\s+)?(?:archivo|documento|fichero|carpeta)\s+(.+)$").expect("valid regex"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_folder_and_coordinate_commands_retain_their_routing() {
        for text in [
            "¡Abre la carpeta\u{00a0}de Descargas!",
            "OPEN my downloads\tfolder.",
        ] {
            assert_eq!(
                IntentRouter::parse(text),
                Some(DirectIntent::OpenKnownFolder {
                    folder: KnownFolder::Downloads,
                })
            );
        }
        assert_eq!(
            IntentRouter::parse("Mueve el ratón a -20, 40."),
            Some(DirectIntent::MovePointer { x: -20, y: 40 })
        );
        assert_eq!(
            IntentRouter::parse("Mueve el ratón a -20, 40 y abre notas"),
            None
        );
    }

    #[test]
    fn opens_apps_in_spanish_and_english() {
        assert_eq!(
            IntentRouter::parse("Abre Firefox"),
            Some(DirectIntent::OpenApplication {
                name: "firefox".into()
            })
        );
        assert_eq!(
            IntentRouter::parse("abre el bloc de notas por favor"),
            Some(DirectIntent::OpenApplication {
                name: "notepad".into()
            })
        );
        assert_eq!(
            IntentRouter::parse("¡Abre la calculadora!"),
            Some(DirectIntent::OpenApplication {
                name: "calc".into()
            })
        );
        assert_eq!(
            IntentRouter::parse("open notepad"),
            Some(DirectIntent::OpenApplication {
                name: "notepad".into()
            })
        );
        assert_eq!(
            IntentRouter::parse("abre configuración"),
            Some(DirectIntent::OpenApplication {
                name: "settings".into()
            })
        );
        assert_eq!(
            IntentRouter::parse("abre la carpeta de descargas"),
            Some(DirectIntent::OpenKnownFolder {
                folder: KnownFolder::Downloads
            })
        );
        assert_eq!(
            IntentRouter::parse("open the downloads folder"),
            Some(DirectIntent::OpenKnownFolder {
                folder: KnownFolder::Downloads
            })
        );
    }

    #[test]
    fn opens_known_websites_and_urls_without_launching_unknown_exes() {
        assert_eq!(
            IntentRouter::parse("abre infojobs"),
            Some(DirectIntent::OpenWebsite {
                url: "https://www.infojobs.net/".into()
            })
        );
        assert_eq!(
            IntentRouter::parse("metete en infojobs"),
            Some(DirectIntent::OpenWebsite {
                url: "https://www.infojobs.net/".into()
            })
        );
        assert_eq!(
            IntentRouter::parse("entra en la web de youtube"),
            Some(DirectIntent::OpenWebsite {
                url: "https://www.youtube.com/".into()
            })
        );
        assert_eq!(
            IntentRouter::parse("abre la página de google"),
            Some(DirectIntent::OpenWebsite {
                url: "https://www.google.com/".into()
            })
        );
        assert_eq!(
            IntentRouter::parse("open https://example.com/docs"),
            Some(DirectIntent::OpenWebsite {
                url: "https://example.com/docs".into()
            })
        );
        assert_eq!(IntentRouter::parse("abre infojobs y busca ofertas"), None);
        assert_eq!(
            IntentRouter::parse("LinkedIn."),
            Some(DirectIntent::OpenWebsite {
                url: "https://www.linkedin.com/".into()
            })
        );
        assert_eq!(
            IntentRouter::parse("https://www.linkedin.com/in/ismadev/"),
            Some(DirectIntent::OpenWebsite {
                url: "https://www.linkedin.com/in/ismadev/".into()
            })
        );
        assert!(is_desktop_action_request("LinkedIn."));
        assert!(is_desktop_action_request("abre infojobs y busca ofertas"));
        assert!(is_desktop_action_request("metete en infojobs"));
        assert!(is_desktop_action_request("¿Qué ventanas tengo abiertas?"));
        assert!(!is_desktop_action_request("¿Qué es Rust?"));
        assert!(!is_desktop_action_request("hola"));
    }

    #[test]
    fn complex_browser_commands_are_not_direct() {
        assert_eq!(
            IntentRouter::parse("Abre Firefox y busca información sobre Rust"),
            None
        );
        assert_eq!(
            IntentRouter::parse("open chrome and search for weather"),
            None
        );
        assert_eq!(
            IntentRouter::parse("abre la carpeta de descargas y busca mi currículum"),
            None
        );
    }

    #[test]
    fn searches_files_with_known_folders_and_paths() {
        assert_eq!(
            IntentRouter::parse("Busca mi currículum en Descargas"),
            Some(DirectIntent::SearchFiles {
                query: "currículum".into(),
                directory: Some(SearchDirectory::Known(KnownFolder::Downloads))
            })
        );
        assert_eq!(
            IntentRouter::parse("busca el archivo informe en documentos"),
            Some(DirectIntent::SearchFiles {
                query: "informe".into(),
                directory: Some(SearchDirectory::Known(KnownFolder::Documents))
            })
        );
        assert_eq!(
            IntentRouter::parse("find report.pdf in downloads"),
            Some(DirectIntent::SearchFiles {
                query: "report.pdf".into(),
                directory: Some(SearchDirectory::Known(KnownFolder::Downloads))
            })
        );
        assert_eq!(
            IntentRouter::parse("busca factura en C:\\Users\\atton\\Documents"),
            Some(DirectIntent::SearchFiles {
                query: "factura".into(),
                directory: Some(SearchDirectory::Path("c:\\users\\atton\\documents".into()))
            })
        );
        assert_eq!(
            IntentRouter::parse("busca mi tesis"),
            Some(DirectIntent::SearchFiles {
                query: "tesis".into(),
                directory: None
            })
        );
    }

    #[test]
    fn informational_web_queries_are_not_file_searches() {
        assert_eq!(IntentRouter::parse("busca información sobre Rust"), None);
        assert_eq!(
            IntentRouter::parse("busca información sobre Rust en google"),
            None
        );
        assert_eq!(
            IntentRouter::parse("search for information about rust"),
            None
        );
        assert_eq!(IntentRouter::parse("find the weather in london"), None);
        assert_eq!(
            IntentRouter::parse("busca mi información de contacto"),
            None
        );
    }

    #[test]
    fn simple_deterministic_commands() {
        assert_eq!(
            IntentRouter::parse("¿Qué ventanas tengo abiertas?"),
            Some(DirectIntent::ListWindows)
        );
        assert_eq!(
            IntentRouter::parse("list open windows"),
            Some(DirectIntent::ListWindows)
        );
        assert_eq!(
            IntentRouter::parse("Lee lo que aparece en pantalla"),
            Some(DirectIntent::ReadScreen)
        );
        assert_eq!(
            IntentRouter::parse("read the screen"),
            Some(DirectIntent::ReadScreen)
        );
        assert_eq!(
            IntentRouter::parse("Cuánta memoria tengo"),
            Some(DirectIntent::ReadSystemInfo)
        );
        assert_eq!(
            IntentRouter::parse("lee el portapapeles"),
            Some(DirectIntent::ReadClipboard)
        );
        assert_eq!(
            IntentRouter::parse("lista los procesos"),
            Some(DirectIntent::ListProcesses)
        );
    }

    #[test]
    fn window_commands() {
        assert_eq!(
            IntentRouter::parse("maximiza esta ventana"),
            Some(DirectIntent::MaximizeActiveWindow)
        );
        assert_eq!(
            IntentRouter::parse("minimiza la ventana"),
            Some(DirectIntent::MinimizeActiveWindow)
        );
        assert_eq!(
            IntentRouter::parse("cambia el tamaño de esta ventana a 800x600"),
            Some(DirectIntent::MoveActiveWindow {
                x: None,
                y: None,
                width: Some(800),
                height: Some(600)
            })
        );
        assert_eq!(
            IntentRouter::parse("resize this window to 1280 by 720"),
            Some(DirectIntent::MoveActiveWindow {
                x: None,
                y: None,
                width: Some(1280),
                height: Some(720)
            })
        );
        assert_eq!(
            IntentRouter::parse("enfoca la ventana de Firefox"),
            Some(DirectIntent::FocusWindow {
                title_query: "firefox".into()
            })
        );
    }

    #[test]
    fn unknown_or_empty_utterances_return_none() {
        assert_eq!(IntentRouter::parse(""), None);
        assert_eq!(IntentRouter::parse("   "), None);
        assert_eq!(
            IntentRouter::parse("organiza mis descargas por tipos de archivo"),
            None
        );
        assert_eq!(
            IntentRouter::parse("cierra las ventanas que no necesito"),
            None
        );
        assert_eq!(
            IntentRouter::parse("abre el último documento que estaba editando"),
            None
        );
        assert_eq!(
            IntentRouter::parse("hazme un resumen de este documento"),
            None
        );
    }

    #[test]
    fn move_pointer_intent_accepts_short_es_en_phrases() {
        assert_eq!(
            IntentRouter::parse("mueve el ratón a 780,420"),
            Some(DirectIntent::MovePointer { x: 780, y: 420 })
        );
        assert_eq!(
            IntentRouter::parse("Move the pointer to 600 400"),
            Some(DirectIntent::MovePointer { x: 600, y: 400 })
        );
        assert_eq!(
            IntentRouter::parse("mueve el ratón a -100, 50"),
            Some(DirectIntent::MovePointer { x: -100, y: 50 })
        );
        assert_eq!(IntentRouter::parse("mueve el ratón"), None);
    }
}
