"""Every text sent to Muse is built here, so it is easy to tune."""
import json
import re

DEFAULT_STYLE = ('Photorealistic cinematic film still quality, 35mm film look, natural skin texture, '
                 'soft motivated lighting, shallow depth of field.')

# --------------------------------------------------------------------------
# Script splitting
# --------------------------------------------------------------------------
SCENE_RE = re.compile(r'^\s*(?:\*\*|#+\s*)?(SCENE|CẢNH|CANH|INT\.|EXT\.|INT/EXT\.?)\b.*$', re.IGNORECASE | re.MULTILINE)


def split_scenes(script):
    """Split on lines that start with SCENE / CẢNH / INT. / EXT. Falls back to chunks of ~350 words."""
    script = script.replace('\r\n', '\n').strip()
    marks = [m.start() for m in SCENE_RE.finditer(script)]
    scenes = []
    if marks:
        head = script[:marks[0]].strip()
        bounds = marks + [len(script)]
        for i in range(len(marks)):
            block = script[bounds[i]:bounds[i + 1]].strip()
            if i == 0 and head:
                block = head + '\n' + block
            if block:
                title = block.split('\n', 1)[0].strip(' *#')[:120]
                scenes.append({'title': title, 'text': block})
        return scenes
    words = script.split()
    chunk = 350
    for i in range(0, len(words), chunk):
        scenes.append({'title': f'Đoạn {i // chunk + 1}', 'text': ' '.join(words[i:i + chunk])})
    return scenes


# --------------------------------------------------------------------------
# Parsing prompts (Muse chat)
# --------------------------------------------------------------------------
def bible_prompt(title, script):
    return (
        'You are a film pre-production assistant. Read the screenplay below and list every character who '
        'appears on screen and every distinct location.\n'
        'Reply with ONLY a JSON object, no prose, no markdown code fences, in exactly this shape:\n'
        '{"characters":[{"id":"short-lowercase-id","name":"Name","age":30,"gender":"man|woman|boy|girl",'
        '"appearance":"face shape, eye color, hair color, length and style, skin tone, build, one distinctive '
        'feature. Concrete visual words only","voice":"pitch, accent and pace of the voice",'
        '"outfits":[{"id":"o1","label":"which scenes or day","description":"exact clothing, colors, materials"}]}],'
        '"locations":[{"id":"short-lowercase-id","name":"Name","description":"concrete visual description: '
        'architecture, furniture and props, colors, light sources","time_of_day":"day|night|dusk|dawn"}]}\n'
        'Rules: when the screenplay does not describe a look, invent concrete details that fit the story. '
        'Give a character one outfit per distinct day of the story. Use the same location id for the same '
        'place even at different times. Do not create any files, images or videos.\n\n'
        f'TITLE: {title}\n\nSCREENPLAY:\n{script}'
    )


def shots_prompt(bible, scene_index, scene):
    chars = []
    for c in bible.get('characters', []):
        outfits = '; '.join(f"{o['id']} = {o.get('label') or o.get('description', '')[:40]}" for o in c.get('outfits', []))
        chars.append(f"- {c['id']} = {c['name']} (outfits: {outfits or 'none'})")
    locs = [f"- {l['id']} = {l['name']}" for l in bible.get('locations', [])]
    return (
        'You are a film director writing a shot list for an AI video model that makes 10-second clips with '
        'sound and lip-synced dialogue.\n'
        'Characters (use these ids):\n' + '\n'.join(chars) + '\n'
        'Locations (use these ids):\n' + '\n'.join(locs) + '\n\n'
        'Split the scene below into shots that cover every line of dialogue, in order, word for word.\n'
        'Reply with ONLY a JSON object, no prose, no markdown code fences, in exactly this shape:\n'
        '{"shots":[{"location":"location id","characters":[{"id":"character id","outfit":"outfit id"}],'
        '"camera":"framing and camera movement","action":"what happens on screen, one action, present tense",'
        '"dialogue":[{"speaker":"character id","emotion":"one or two words","line":"exact words"}],'
        '"sound":"ambient sound, no music"}]}\n'
        'Rules: each shot is about 10 seconds; at most 2 dialogue lines and 22 words per shot; prefer one '
        'speaker per shot and give the reply its own shot, framed as a close-up or over-the-shoulder; after '
        'an emotional line add a short silent reaction or detail shot (dialogue: []); list in "characters" '
        'only the people visible in the shot; keep every line exactly as written; vary wide, medium and '
        'close-up framing like a real film. Do not create any files, images or videos.\n\n'
        f'SCENE {scene_index + 1}:\n{scene["text"]}'
    )


def retry_suffix():
    return ('\n\nIMPORTANT: your previous answer could not be read. Answer with one valid JSON object only, '
            'starting with { and ending with }, nothing else.')


def extract_json(text):
    unfenced = re.sub(r'```(?:json)?', '', text or '', flags=re.IGNORECASE).strip()
    a, b = unfenced.find('{'), unfenced.rfind('}')
    if a < 0 or b <= a:
        return None
    try:
        return json.loads(unfenced[a:b + 1])
    except ValueError:
        return None


# --------------------------------------------------------------------------
# Image / video prompts
# --------------------------------------------------------------------------
def _ratio(aspect):
    return f'In exactly {aspect} aspect ratio ({"landscape" if aspect == "16:9" else "portrait"})'


def outfit_of(char, outfit_id):
    for o in char.get('outfits', []):
        if o.get('id') == outfit_id:
            return o.get('description', '')
    outs = char.get('outfits') or []
    return outs[0].get('description', '') if outs else ''


def character_ref_prompt(char, settings):
    outfit = outfit_of(char, None)
    age = f"{char.get('age')}-year-old " if char.get('age') else ''
    return (
        f"In exactly 16:9 aspect ratio (landscape), a character reference sheet, one photograph: "
        f"{char['name']}, a {age}{char.get('gender') or 'person'}, {char.get('appearance', '')}"
        + (f", wearing {outfit}" if outfit else '') + '. '
        'Three views of the same person side by side on a plain light grey studio background: a front close-up '
        'portrait, a three-quarter medium shot and a full-body standing shot. Same face, hair and clothes in all '
        'three views, soft even studio light, no text, no labels. ' + settings.get('style', DEFAULT_STYLE)
    )


def location_ref_prompt(loc, settings):
    return (
        f"{_ratio(settings.get('aspect', '16:9'))}, an establishing shot with no people: {loc['name']}. "
        f"{loc.get('description', '')} Time of day: {loc.get('time_of_day', 'day')}. "
        + settings.get('style', DEFAULT_STYLE) + ' No text, no people.'
    )


def _cast(project, shot):
    """Characters of the shot that exist in the bible: [(char, outfit_desc, ref_asset or None)]."""
    by_id = {c['id']: c for c in project['characters']}
    cast = []
    for entry in shot.get('characters', []):
        c = by_id.get(entry.get('id'))
        if c:
            cast.append((c, outfit_of(c, entry.get('outfit')), selected_asset(c.get('ref'))))
    return cast


def _location(project, shot):
    for l in project['locations']:
        if l['id'] == shot.get('location'):
            return l
    return None


def selected_asset(slot):
    if not slot or slot.get('selected') is None:
        return None
    takes = slot.get('takes') or []
    i = slot['selected']
    return takes[i].get('assetId') if 0 <= i < len(takes) else None


def _dialogue_text(project, shot):
    by_id = {c['id']: c for c in project['characters']}
    parts = []
    for d in shot.get('dialogue', []):
        line = (d.get('line') or '').strip()
        if not line:
            continue
        c = by_id.get(d.get('speaker'))
        name = c['name'] if c else (d.get('speaker') or 'Someone')
        voice = f", in a {c['voice']} voice" if c and c.get('voice') else ''
        emo = f" ({d['emotion']})" if d.get('emotion') else ''
        parts.append(f'{name}{emo}{voice} says: "{line}"')
    return ' Then '.join(parts) if parts else 'Nobody speaks.'


def keyframe_job(project, shot, settings):
    """First frame of the shot (image job), built from the character and location references."""
    inputs, lines, n = {}, [], 0
    for c, outfit, asset in _cast(project, shot):
        if asset and n < 8:
            n += 1
            inputs[f'image_{n}'] = asset
            lines.append(f"{c['name']} is the person from image_{n}: keep the face, hair and body exactly as in "
                         f"image_{n}" + (f", wearing {outfit}" if outfit else '') + '.')
        else:
            lines.append(f"{c['name']}: {c.get('appearance', '')}" + (f", wearing {outfit}" if outfit else '') + '.')
    loc = _location(project, shot)
    if loc:
        asset = selected_asset(loc.get('ref'))
        if asset:
            n += 1
            inputs[f'image_{n}'] = asset
            tod = f" Time of day: {loc['time_of_day']}." if loc.get('time_of_day') else ''
            lines.append(f"The place is the location from image_{n}: same architecture, props and lighting, "
                         f"not mirrored.{tod}")
        else:
            lines.append(f"Place: {loc['name']}, {loc.get('description', '')}")
    prompt = (f"{_ratio(settings.get('aspect', '16:9'))}, one single cinematic film frame (not a collage, not a "
              f"reference sheet): {shot.get('action', '')} Camera: {shot.get('camera', '')}. " + ' '.join(lines)
              + ' ' + settings.get('style', DEFAULT_STYLE) + ' No text, no subtitles.')
    return prompt, inputs


def video_job(project, shot, settings, keyframe_asset=None):
    """The 10-second clip. With a keyframe it animates image_1; otherwise it composes from the references."""
    aspect = settings.get('aspect', '16:9')
    inputs, lines, n = {}, [], 0
    if keyframe_asset:
        n = 1
        inputs['image_1'] = keyframe_asset
        head = (f"Animate image_1 in exactly {aspect} aspect ratio, about 10 seconds, keep the same framing, "
                f"people, place and lighting as image_1: {shot.get('action', '')} Camera: {shot.get('camera', '')}.")
    else:
        head = (f"{_ratio(aspect)}, a 10-second cinematic shot: {shot.get('action', '')} "
                f"Camera: {shot.get('camera', '')}.")
    for c, outfit, asset in _cast(project, shot):
        if asset and n < 8:
            n += 1
            inputs[f'image_{n}'] = asset
            lines.append(f"{c['name']} looks exactly like the person in image_{n}"
                         + (f", wearing {outfit}" if outfit else '') + '.')
        else:
            lines.append(f"{c['name']}: {c.get('appearance', '')}" + (f", wearing {outfit}" if outfit else '') + '.')
    if not keyframe_asset:
        loc = _location(project, shot)
        if loc:
            asset = selected_asset(loc.get('ref'))
            if asset:
                n += 1
                inputs[f'image_{n}'] = asset
                lines.append(f"The place is the location from image_{n}, same layout and lighting.")
            else:
                lines.append(f"Place: {loc['name']}, {loc.get('description', '')}")
    sound = shot.get('sound') or 'natural ambient sound'
    prompt = (head + ' ' + ' '.join(lines) + ' ' + _dialogue_text(project, shot)
              + f' Sound: {sound}. Realistic lip sync. No music, no subtitles, no on-screen text. '
              + settings.get('style', DEFAULT_STYLE))
    return prompt, inputs


def referenced_inputs_ok(prompt, inputs):
    """The API answers 400 when the prompt names image_N that was not passed."""
    named = set(re.findall(r'\b((?:image|video|audio)_\d)\b', prompt))
    return named.issubset(set(inputs.keys()))
