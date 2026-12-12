//! Every text sent to Muse is built here, so it is easy to tune.
use regex::Regex;
use serde_json::{json, Map, Value};
use std::sync::OnceLock;

use crate::store::{find, s};

pub const DEFAULT_STYLE: &str = "Photorealistic cinematic film still quality, 35mm film look, natural skin texture, \
soft motivated lighting, shallow depth of field.";

fn style(settings: &Value) -> String {
    let st = s(settings, "style");
    if st.trim().is_empty() { DEFAULT_STYLE.into() } else { st }
}

fn aspect(settings: &Value) -> String {
    let a = s(settings, "aspect");
    if a.is_empty() { "16:9".into() } else { a }
}

fn ratio(a: &str) -> String {
    format!("In exactly {a} aspect ratio ({})", if a == "16:9" { "landscape" } else { "portrait" })
}

// ------------------------------------------------------------------ script splitting
pub struct Scene {
    pub title: String,
    pub text: String,
}

pub fn split_scenes(script: &str) -> Vec<Scene> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?im)^\s*(?:\*\*|#+\s*)?(SCENE|CẢNH|CANH|INT\.|EXT\.|INT/EXT\.?)\b.*$").unwrap());
    let script = script.replace("\r\n", "\n");
    let script = script.trim();
    let marks: Vec<usize> = re.find_iter(script).map(|m| m.start()).collect();
    let mut out = vec![];
    if !marks.is_empty() {
        let head = script[..marks[0]].trim();
        let mut bounds = marks.clone();
        bounds.push(script.len());
        for i in 0..marks.len() {
            let mut block = script[bounds[i]..bounds[i + 1]].trim().to_string();
            if i == 0 && !head.is_empty() {
                block = format!("{head}\n{block}");
            }
            if !block.is_empty() {
                let title: String = block.lines().next().unwrap_or("").trim_matches(|c| c == ' ' || c == '*' || c == '#').chars().take(120).collect();
                out.push(Scene { title, text: block });
            }
        }
        return out;
    }
    let words: Vec<&str> = script.split_whitespace().collect();
    for (n, chunk) in words.chunks(350).enumerate() {
        out.push(Scene { title: format!("Đoạn {}", n + 1), text: chunk.join(" ") });
    }
    out
}

// ------------------------------------------------------------------ parsing prompts (Muse chat)
pub fn bible_prompt(title: &str, script: &str) -> String {
    format!(
        "You are a film pre-production assistant. Read the screenplay below and list every character who \
appears on screen and every distinct location.\n\
Reply with ONLY a JSON object, no prose, no markdown code fences, in exactly this shape:\n\
{{\"characters\":[{{\"id\":\"short-lowercase-id\",\"name\":\"Name\",\"age\":30,\"gender\":\"man|woman|boy|girl\",\
\"appearance\":\"face shape, eye color, hair color, length and style, skin tone, build, one distinctive feature. Concrete visual words only\",\
\"voice\":\"pitch, accent and pace of the voice\",\
\"outfits\":[{{\"id\":\"o1\",\"label\":\"which scenes or day\",\"description\":\"exact clothing, colors, materials\"}}]}}],\
\"locations\":[{{\"id\":\"short-lowercase-id\",\"name\":\"Name\",\"description\":\"concrete visual description: architecture, \
furniture and props, colors, light sources\",\"time_of_day\":\"day|night|dusk|dawn\"}}]}}\n\
Rules: when the screenplay does not describe a look, invent concrete details that fit the story. Give a character one \
outfit per distinct day of the story. Use the same location id for the same place even at different times. Do not \
create any files, images or videos.\n\nTITLE: {title}\n\nSCREENPLAY:\n{script}"
    )
}

pub fn shots_prompt(characters: &Value, locations: &Value, scene_index: usize, scene_text: &str) -> String {
    let mut chars = vec![];
    for c in characters.as_array().into_iter().flatten() {
        let outfits: Vec<String> = c["outfits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|o| {
                let label = s(o, "label");
                let l = if label.is_empty() { s(o, "description").chars().take(40).collect() } else { label };
                format!("{} = {}", s(o, "id"), l)
            })
            .collect();
        chars.push(format!(
            "- {} = {} (outfits: {})",
            s(c, "id"),
            s(c, "name"),
            if outfits.is_empty() { "none".into() } else { outfits.join("; ") }
        ));
    }
    let locs: Vec<String> =
        locations.as_array().into_iter().flatten().map(|l| format!("- {} = {}", s(l, "id"), s(l, "name"))).collect();
    format!(
        "You are a film director writing a shot list for an AI video model that makes 10-second clips with \
sound and lip-synced dialogue.\nCharacters (use these ids):\n{}\nLocations (use these ids):\n{}\n\n\
Split the scene below into shots that cover every line of dialogue, in order, word for word.\n\
Reply with ONLY a JSON object, no prose, no markdown code fences, in exactly this shape:\n\
{{\"shots\":[{{\"location\":\"location id\",\"characters\":[{{\"id\":\"character id\",\"outfit\":\"outfit id\"}}],\
\"camera\":\"framing and camera movement\",\"action\":\"what happens on screen, one action, present tense\",\
\"dialogue\":[{{\"speaker\":\"character id\",\"emotion\":\"one or two words\",\"line\":\"exact words\"}}],\
\"sound\":\"ambient sound, no music\"}}]}}\n\
Rules: each shot is about 10 seconds; at most 2 dialogue lines and 22 words per shot; prefer one speaker per shot \
and give the reply its own shot, framed as a close-up or over-the-shoulder; after an emotional line add a short \
silent reaction or detail shot (dialogue: []); list in \"characters\" only the people visible in the shot; keep every \
line exactly as written; vary wide, medium and close-up framing like a real film. Do not create any files, images or \
videos.\n\nSCENE {}:\n{}",
        chars.join("\n"),
        locs.join("\n"),
        scene_index + 1,
        scene_text
    )
}

pub const RETRY_SUFFIX: &str = "\n\nIMPORTANT: your previous answer could not be read. Answer with one valid JSON object \
only, starting with { and ending with }, nothing else.";

pub fn extract_json(text: &str) -> Option<Value> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)```(?:json)?").unwrap());
    let t = re.replace_all(text, "");
    let t = t.trim();
    let a = t.find('{')?;
    let b = t.rfind('}')?;
    if b <= a {
        return None;
    }
    serde_json::from_str(&t[a..=b]).ok()
}

// ------------------------------------------------------------------ image / video prompts
pub fn outfit_of(ch: &Value, outfit_id: &str) -> String {
    let outs = ch["outfits"].as_array().cloned().unwrap_or_default();
    if let Some(o) = outs.iter().find(|o| o["id"].as_str() == Some(outfit_id)) {
        return s(o, "description");
    }
    outs.first().map(|o| s(o, "description")).unwrap_or_default()
}

pub fn selected_asset(slot: &Value) -> Option<String> {
    let i = slot["selected"].as_u64()? as usize;
    slot["takes"].as_array()?.get(i)?["assetId"].as_str().map(String::from)
}

pub fn character_ref_prompt(ch: &Value, settings: &Value) -> String {
    let outfit = outfit_of(ch, "");
    let age = match &ch["age"] {
        Value::Null => String::new(),
        Value::String(x) if x.is_empty() => String::new(),
        v => format!("{}-year-old ", v.as_str().map(String::from).unwrap_or_else(|| v.to_string())),
    };
    let gender = { let g = s(ch, "gender"); if g.is_empty() { "person".into() } else { g } };
    format!(
        "In exactly 16:9 aspect ratio (landscape), a character reference sheet, one photograph: {}, a {}{}, {}{}. \
Three views of the same person side by side on a plain light grey studio background: a front close-up portrait, a \
three-quarter medium shot and a full-body standing shot. Same face, hair and clothes in all three views, soft even \
studio light, no text, no labels. {}",
        s(ch, "name"),
        age,
        gender,
        s(ch, "appearance"),
        if outfit.is_empty() { String::new() } else { format!(", wearing {outfit}") },
        style(settings)
    )
}

pub fn location_ref_prompt(loc: &Value, settings: &Value) -> String {
    let tod = { let t = s(loc, "time_of_day"); if t.is_empty() { "day".into() } else { t } };
    format!(
        "{}, an establishing shot with no people: {}. {} Time of day: {}. {} No text, no people.",
        ratio(&aspect(settings)),
        s(loc, "name"),
        s(loc, "description"),
        tod,
        style(settings)
    )
}

/// Characters of the shot that exist in the bible: (character, outfit description, reference asset).
fn cast(p: &Value, shot: &Value) -> Vec<(Value, String, Option<String>)> {
    let mut out = vec![];
    for e in shot["characters"].as_array().into_iter().flatten() {
        if let Some(c) = find(&p["characters"], e["id"].as_str().unwrap_or("")) {
            out.push((c.clone(), outfit_of(c, e["outfit"].as_str().unwrap_or("")), selected_asset(&c["ref"])));
        }
    }
    out
}

fn dialogue_text(p: &Value, shot: &Value) -> String {
    let mut parts = vec![];
    for d in shot["dialogue"].as_array().into_iter().flatten() {
        let line = s(d, "line");
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let c = find(&p["characters"], d["speaker"].as_str().unwrap_or(""));
        let name = match c {
            Some(c) => s(c, "name"),
            None => { let sp = s(d, "speaker"); if sp.is_empty() { "Someone".into() } else { sp } }
        };
        let voice = c.map(|c| s(c, "voice")).filter(|v| !v.is_empty()).map(|v| format!(", in a {v} voice")).unwrap_or_default();
        let emo = { let e = s(d, "emotion"); if e.is_empty() { String::new() } else { format!(" ({e})") } };
        parts.push(format!("{name}{emo}{voice} says: \"{line}\""));
    }
    if parts.is_empty() { "Nobody speaks.".into() } else { parts.join(" Then ") }
}

fn with_outfit(o: &str) -> String {
    if o.is_empty() { String::new() } else { format!(", wearing {o}") }
}

/// First frame of the shot (image job), built from the character and location references.
pub fn keyframe_job(p: &Value, shot: &Value, settings: &Value) -> (String, Value) {
    let mut inputs = Map::new();
    let mut lines = vec![];
    let mut n = 0;
    for (c, outfit, asset) in cast(p, shot) {
        match asset {
            Some(a) if n < 8 => {
                n += 1;
                inputs.insert(format!("image_{n}"), json!(a));
                lines.push(format!(
                    "{} is the person from image_{n}: keep the face, hair and body exactly as in image_{n}{}.",
                    s(&c, "name"),
                    with_outfit(&outfit)
                ));
            }
            _ => lines.push(format!("{}: {}{}.", s(&c, "name"), s(&c, "appearance"), with_outfit(&outfit))),
        }
    }
    if let Some(loc) = find(&p["locations"], shot["location"].as_str().unwrap_or("")) {
        match selected_asset(&loc["ref"]) {
            Some(a) => {
                n += 1;
                inputs.insert(format!("image_{n}"), json!(a));
                let tod = s(loc, "time_of_day");
                let tod = if tod.is_empty() { String::new() } else { format!(" Time of day: {tod}.") };
                lines.push(format!(
                    "The place is the location from image_{n}: same architecture, props and lighting, not mirrored.{tod}"
                ));
            }
            None => lines.push(format!("Place: {}, {}", s(loc, "name"), s(loc, "description"))),
        }
    }
    let prompt = format!(
        "{}, one single cinematic film frame (not a collage, not a reference sheet): {} Camera: {}. {} {} No text, no subtitles.",
        ratio(&aspect(settings)),
        s(shot, "action"),
        s(shot, "camera"),
        lines.join(" "),
        style(settings)
    );
    (prompt, Value::Object(inputs))
}

/// The 10-second clip. With a keyframe it animates image_1; otherwise it composes from the references.
pub fn video_job(p: &Value, shot: &Value, settings: &Value, keyframe: Option<&str>) -> (String, Value) {
    let a = aspect(settings);
    let mut inputs = Map::new();
    let mut lines = vec![];
    let mut n = 0;
    let head = match keyframe {
        Some(k) => {
            n = 1;
            inputs.insert("image_1".into(), json!(k));
            format!(
                "Animate image_1 in exactly {a} aspect ratio, about 10 seconds, keep the same framing, people, place and \
lighting as image_1: {} Camera: {}.",
                s(shot, "action"),
                s(shot, "camera")
            )
        }
        None => format!("{}, a 10-second cinematic shot: {} Camera: {}.", ratio(&a), s(shot, "action"), s(shot, "camera")),
    };
    for (c, outfit, asset) in cast(p, shot) {
        match asset {
            Some(x) if n < 8 => {
                n += 1;
                inputs.insert(format!("image_{n}"), json!(x));
                lines.push(format!("{} looks exactly like the person in image_{n}{}.", s(&c, "name"), with_outfit(&outfit)));
            }
            _ => lines.push(format!("{}: {}{}.", s(&c, "name"), s(&c, "appearance"), with_outfit(&outfit))),
        }
    }
    if keyframe.is_none() {
        if let Some(loc) = find(&p["locations"], shot["location"].as_str().unwrap_or("")) {
            match selected_asset(&loc["ref"]) {
                Some(x) => {
                    n += 1;
                    inputs.insert(format!("image_{n}"), json!(x));
                    lines.push(format!("The place is the location from image_{n}, same layout and lighting."));
                }
                None => lines.push(format!("Place: {}, {}", s(loc, "name"), s(loc, "description"))),
            }
        }
    }
    let sound = { let x = s(shot, "sound"); if x.is_empty() { "natural ambient sound".into() } else { x } };
    let prompt = format!(
        "{head} {} {} Sound: {sound}. Realistic lip sync. No music, no subtitles, no on-screen text. {}",
        lines.join(" "),
        dialogue_text(p, shot),
        style(settings)
    );
    (prompt, Value::Object(inputs))
}

/// The API answers 400 when the prompt names image_N that was not passed.
pub fn referenced_inputs_ok(prompt: &str, inputs: &Value) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\b((?:image|video|audio)_\d)\b").unwrap());
    re.captures_iter(prompt).all(|c| inputs.get(&c[1]).is_some())
}
