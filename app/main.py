"""Muse Film Studio: local web app. Run: python -m uvicorn app.main:app --port 8765"""
import os
import time

from fastapi import FastAPI, HTTPException, Request
from fastapi.responses import FileResponse, HTMLResponse, JSONResponse

from . import prompts as P
from .assemble import start_export
from .muse import Muse, MuseError
from .store import PROJECTS, Store, lock, new_slot, now
from .worker import BuildError, Worker

store = Store()
worker = Worker(store)
app = FastAPI(title='Muse Film Studio')
STATIC = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'static')


@app.on_event('startup')
def _start():
    worker.start()


def proj(pid):
    p = store.get(pid)
    if not p:
        raise HTTPException(404, 'Không tìm thấy dự án')
    return p


def ok(**extra):
    return {'ok': True, **extra}


# ---------------------------------------------------------------- pages
@app.get('/', response_class=HTMLResponse)
def index():
    with open(os.path.join(STATIC, 'index.html'), encoding='utf-8') as f:
        return f.read()


@app.get('/media/{pid}/{path:path}')
def media(pid: str, path: str):
    base = os.path.realpath(os.path.join(PROJECTS, pid))
    full = os.path.realpath(os.path.join(base, path))
    if not full.startswith(base + os.sep) or not os.path.isfile(full):
        raise HTTPException(404)
    return FileResponse(full)


# ---------------------------------------------------------------- settings / account
@app.get('/api/settings')
def get_settings():
    return store.public_settings()


@app.put('/api/settings')
async def put_settings(req: Request):
    store.save_settings(await req.json())
    return store.public_settings()


@app.get('/api/status')
def status():
    return worker.status()


@app.get('/api/account')
def account():
    s = store.settings
    if not s.get('token') or not s.get('email'):
        return {'error': 'Chưa cài đặt token và email.'}
    try:
        acc = Muse(s['token'], s['email']).account()
        q = acc.get('quota') or {}
        return {'email': s['email'], 'health': acc.get('health'), 'tier': q.get('tier'),
                'percentUsed': q.get('percentUsed'), 'resetsAt': q.get('resetsAt'),
                'quotaStatus': q.get('quotaStatus')}
    except MuseError as e:
        return {'error': str(e)}


@app.post('/api/resume')
def resume():
    return ok(requeued=worker.resume())


# ---------------------------------------------------------------- projects
@app.get('/api/projects')
def list_projects():
    with lock:
        out = []
        for p in store.projects.values():
            shots = [s for s in p['shots'] if not s.get('skip')]
            done = sum(1 for s in shots if s['video'].get('selected') is not None)
            out.append({'id': p['id'], 'title': p['title'], 'created': p['created'], 'stage': p['stage'],
                        'shots': len(shots), 'done': done})
        return sorted(out, key=lambda x: x['created'], reverse=True)


@app.post('/api/projects')
async def create_project(req: Request):
    body = await req.json()
    title = (body.get('title') or '').strip()
    script = (body.get('script') or '').strip()
    if not title or not script:
        raise HTTPException(400, 'Cần tiêu đề và kịch bản')
    return store.create(title, script)


@app.get('/api/projects/{pid}')
def get_project(pid: str):
    with lock:
        return JSONResponse(proj(pid))


@app.delete('/api/projects/{pid}')
def delete_project(pid: str):
    proj(pid)
    store.delete(pid)
    return ok()


@app.put('/api/projects/{pid}/script')
async def put_script(pid: str, req: Request):
    body = await req.json()
    with lock:
        p = proj(pid)
        p['title'] = body.get('title', p['title']).strip() or p['title']
        p['script'] = body.get('script', p['script'])
        store.save(pid)
    return ok()


# ---------------------------------------------------------------- step 2: bible
@app.post('/api/projects/{pid}/parse_bible')
def parse_bible(pid: str):
    with lock:
        p = proj(pid)
        b = p['parse']['bible']
        if b.get('status') in ('queued', 'running'):
            return ok(started=False)
        b.update({'chatId': None, 'tries': 0, 'error': None})
        store.save(pid)
    worker.enqueue(pid, 'bible')
    return ok(started=True)


@app.put('/api/projects/{pid}/bible')
async def put_bible(pid: str, req: Request):
    """Save edited characters / locations. Media slots and approvals are kept by id."""
    body = await req.json()
    with lock:
        p = proj(pid)
        for key in ('characters', 'locations'):
            if key not in body:
                continue
            old = {x['id']: x for x in p[key]}
            new = []
            for item in body[key]:
                if not item.get('id') or not item.get('name'):
                    continue
                prev = old.get(item['id'], {})
                merged = dict(prev)
                for f in ('name', 'age', 'gender', 'appearance', 'voice', 'outfits', 'description', 'time_of_day'):
                    if f in item:
                        merged[f] = item[f]
                merged['id'] = item['id']
                merged.setdefault('ref', new_slot())
                merged.setdefault('approved', False)
                if 'approved' in item:
                    merged['approved'] = bool(item['approved'])
                new.append(merged)
            p[key] = new
        store.save(pid)
    return ok()


@app.post('/api/projects/{pid}/refs/{kind}/{item}/generate')
async def gen_ref(pid: str, kind: str, item: str, req: Request):
    body = await req.json() if (await req.body()) else {}
    if kind not in ('char', 'loc'):
        raise HTTPException(400)
    with lock:
        p = proj(pid)
        slot = store.slot(p, kind, item)
        if slot is None:
            raise HTTPException(404)
        if 'prompt_override' in body:
            slot['prompt_override'] = body['prompt_override'] or ''
        slot['attempts'] = 0
        store.save(pid)
    return ok(queued=worker.enqueue(pid, kind, item))


@app.post('/api/projects/{pid}/refs/generate_missing')
def gen_missing_refs(pid: str):
    n = 0
    with lock:
        p = proj(pid)
        todo = [('char', c['id']) for c in p['characters'] if c['ref'].get('selected') is None
                and c['ref'].get('status') not in ('queued', 'running')]
        todo += [('loc', l['id']) for l in p['locations'] if l['ref'].get('selected') is None
                 and l['ref'].get('status') not in ('queued', 'running')]
    for kind, item in todo:
        n += worker.enqueue(pid, kind, item)
    return ok(queued=n)


@app.post('/api/projects/{pid}/refs/{kind}/{item}/upload')
async def upload_ref(pid: str, kind: str, item: str, req: Request):
    """Use the user's own picture as the reference (free: uploads use no allowance)."""
    data = await req.body()
    mime = (req.headers.get('content-type') or 'image/jpeg').split(';')[0]
    if mime not in ('image/jpeg', 'image/png', 'image/webp') or not data:
        raise HTTPException(400, 'Chỉ nhận ảnh JPG, PNG hoặc WebP')
    s = store.settings
    if not s.get('token') or not s.get('email'):
        raise HTTPException(400, 'Chưa cài đặt token và email.')
    try:
        asset_id = Muse(s['token'], s['email']).upload(data, mime)
    except Exception as e:
        raise HTTPException(502, f'Tải ảnh lên Muse lỗi: {e}')
    ext = {'image/jpeg': '.jpg', 'image/png': '.png', 'image/webp': '.webp'}[mime]
    with lock:
        p = proj(pid)
        slot = store.slot(p, kind, item)
        rel = f'refs/{kind}-{item}-u{len(slot["takes"]) + 1}{ext}'
        with open(store.dir(pid, rel), 'wb') as f:
            f.write(data)
        slot['takes'].append({'assetId': asset_id, 'file': rel, 'prompt': '(ảnh tải lên)', 'text': '', 'created': now()})
        slot['selected'] = len(slot['takes']) - 1
        slot['status'], slot['error'] = 'done', None
        store.save(pid)
    return ok()


@app.post('/api/projects/{pid}/select/{kind}/{item}')
async def select_take(pid: str, kind: str, item: str, req: Request):
    body = await req.json()
    with lock:
        p = proj(pid)
        slot = store.slot(p, kind, item)
        if slot is None:
            raise HTTPException(404)
        i = int(body.get('take'))
        if not 0 <= i < len(slot['takes']):
            raise HTTPException(400)
        slot['selected'] = i
        store.save(pid)
    return ok()


@app.post('/api/projects/{pid}/approve/{kind}/{item}')
async def approve(pid: str, kind: str, item: str, req: Request):
    body = await req.json()
    with lock:
        p = proj(pid)
        it = store.find(p['characters'] if kind == 'char' else p['locations'], item)
        if not it:
            raise HTTPException(404)
        if body.get('approved') and it['ref'].get('selected') is None:
            raise HTTPException(400, 'Cần có ảnh tham chiếu trước khi duyệt')
        it['approved'] = bool(body.get('approved'))
        store.save(pid)
    return ok()


# ---------------------------------------------------------------- step 3: shots
@app.post('/api/projects/{pid}/parse_shots')
def parse_shots(pid: str):
    with lock:
        p = proj(pid)
        if not p['characters']:
            raise HTTPException(400, 'Cần phân tích nhân vật trước')
        scenes = P.split_scenes(p['script'])
        p['parse']['scenes'] = [{'title': s['title'], 'text': s['text'], 'status': 'idle', 'chatId': None,
                                 'tries': 0, 'error': None, 'shots': []} for s in scenes]
        p['shots'] = []
        p['next_shot'] = 1
        store.save(pid)
    for i in range(len(scenes)):
        worker.enqueue(pid, 'scene', i)
    return ok(scenes=len(scenes))


@app.post('/api/projects/{pid}/parse_scene/{idx}')
def parse_scene(pid: str, idx: int):
    with lock:
        p = proj(pid)
        sc = p['parse']['scenes'][idx]
        sc.update({'chatId': None, 'tries': 0, 'error': None})
        store.save(pid)
    return ok(queued=worker.enqueue(pid, 'scene', idx))


SHOT_FIELDS = ('location', 'characters', 'camera', 'action', 'dialogue', 'sound', 'skip', 'trim_start', 'trim_end',
               'scene', 'scene_title')


@app.put('/api/projects/{pid}/shots')
async def put_shots(pid: str, req: Request):
    """Save the whole edited shot list (order, edits, new and deleted shots). Media is kept by shot id."""
    body = await req.json()
    with lock:
        p = proj(pid)
        old = {s['id']: s for s in p['shots']}
        p.setdefault('next_shot', len(p['shots']) + 1)
        new = []
        for item in body.get('shots', []):
            sid = item.get('id')
            if sid in old:
                s = old[sid]
            else:
                sid = f"s{p['next_shot']:03d}"
                p['next_shot'] += 1
                s = {'id': sid, 'keyframe': new_slot(), 'video': new_slot(), 'skip': False, 'trim_start': 0,
                     'trim_end': 0, 'scene': 0, 'scene_title': '', 'location': '', 'characters': [], 'camera': '',
                     'action': '', 'dialogue': [], 'sound': ''}
            for f in SHOT_FIELDS:
                if f in item:
                    s[f] = item[f]
            new.append(s)
        p['shots'] = new
        store.save(pid)
    return ok()


@app.put('/api/projects/{pid}/shots/{sid}')
async def put_shot(pid: str, sid: str, req: Request):
    body = await req.json()
    with lock:
        p = proj(pid)
        s = store.find(p['shots'], sid)
        if not s:
            raise HTTPException(404)
        for f in SHOT_FIELDS:
            if f in body:
                s[f] = body[f]
        store.save(pid)
    return ok()


@app.get('/api/projects/{pid}/shots/{sid}/prompts')
def shot_prompts(pid: str, sid: str):
    with lock:
        p = proj(pid)
        s = store.find(p['shots'], sid)
        if not s:
            raise HTTPException(404)
        st = store.settings
        kf_prompt, kf_inputs = P.keyframe_job(p, s, st)
        kf_asset = P.selected_asset(s['keyframe']) if st.get('use_keyframe') else None
        v_prompt, v_inputs = P.video_job(p, s, st, kf_asset or ('(khung hình đầu)' if st.get('use_keyframe') else None))
        return {'keyframe': {'auto': kf_prompt, 'override': s['keyframe'].get('prompt_override', ''),
                             'inputs': list(kf_inputs)},
                'video': {'auto': v_prompt, 'override': s['video'].get('prompt_override', ''),
                          'inputs': list(v_inputs)}}


@app.put('/api/projects/{pid}/shots/{sid}/override')
async def put_override(pid: str, sid: str, req: Request):
    body = await req.json()
    with lock:
        p = proj(pid)
        s = store.find(p['shots'], sid)
        if not s:
            raise HTTPException(404)
        for stage in ('keyframe', 'video'):
            if stage in body:
                s[stage]['prompt_override'] = body[stage] or ''
        store.save(pid)
    return ok()


@app.put('/api/projects/{pid}/refs/{kind}/{item}/override')
async def put_ref_override(pid: str, kind: str, item: str, req: Request):
    body = await req.json()
    with lock:
        p = proj(pid)
        slot = store.slot(p, kind, item)
        if slot is None:
            raise HTTPException(404)
        slot['prompt_override'] = body.get('prompt_override') or ''
        store.save(pid)
    return ok()


@app.get('/api/projects/{pid}/refs/{kind}/{item}/prompt')
def ref_prompt(pid: str, kind: str, item: str):
    with lock:
        p = proj(pid)
        it = store.find(p['characters'] if kind == 'char' else p['locations'], item)
        if not it:
            raise HTTPException(404)
        auto = (P.character_ref_prompt(it, store.settings) if kind == 'char'
                else P.location_ref_prompt(it, store.settings))
        return {'auto': auto, 'override': it['ref'].get('prompt_override', '')}


# ---------------------------------------------------------------- step 4: production
@app.post('/api/projects/{pid}/produce')
def produce(pid: str):
    proj(pid)
    return ok(queued=worker.produce(pid))


@app.post('/api/projects/{pid}/shots/{sid}/retake')
async def retake(pid: str, sid: str, req: Request):
    """stage: keyframe | video. With keyframe, the clip is remade from the new frame afterwards."""
    body = await req.json()
    stage = body.get('stage', 'video')
    if stage not in ('keyframe', 'video'):
        raise HTTPException(400)
    with lock:
        p = proj(pid)
        s = store.find(p['shots'], sid)
        if not s:
            raise HTTPException(404)
        slot = s[stage]
        if slot.get('status') in ('queued', 'running'):
            return ok(queued=False, message='Shot này đang chạy')
        if 'prompt_override' in body:
            slot['prompt_override'] = body['prompt_override'] or ''
        slot['attempts'] = 0
        if stage == 'keyframe' and body.get('then_video', True):
            slot['then_video'] = True
        store.save(pid)
    return ok(queued=worker.enqueue(pid, stage, sid))


@app.post('/api/projects/{pid}/shots/{sid}/redownload')
def redownload(pid: str, sid: str):
    s = store.settings
    muse = Muse(s['token'], s['email'])
    fixed = 0
    with lock:
        p = proj(pid)
        shot = store.find(p['shots'], sid)
        todo = [(k, i, t) for k in ('keyframe', 'video') for i, t in enumerate(shot[k]['takes']) if not t.get('file')]
    for k, i, t in todo:
        rel = f"{'clips' if k == 'video' else 'keyframes'}/{k}-{sid}-t{i + 1}{'.mp4' if k == 'video' else '.webp'}"
        try:
            muse.download(t['assetId'], store.dir(pid, rel))
        except Exception:
            continue
        with lock:
            store.find(store.get(pid)['shots'], sid)[k]['takes'][i]['file'] = rel
            store.save(pid)
        fixed += 1
    return ok(fixed=fixed)


# ---------------------------------------------------------------- step 5: export
@app.post('/api/projects/{pid}/music')
async def upload_music(pid: str, req: Request):
    data = await req.body()
    mime = (req.headers.get('content-type') or '').split(';')[0]
    ext = {'audio/mpeg': '.mp3', 'audio/mp3': '.mp3', 'audio/wav': '.wav', 'audio/x-wav': '.wav',
           'audio/mp4': '.m4a', 'audio/x-m4a': '.m4a', 'audio/aac': '.aac', 'audio/ogg': '.ogg'}.get(mime)
    if not ext or not data:
        raise HTTPException(400, 'Chỉ nhận file MP3, WAV, M4A, AAC hoặc OGG')
    rel = f'export/music{ext}'
    with open(store.dir(pid, rel), 'wb') as f:
        f.write(data)
    with lock:
        p = proj(pid)
        p['export']['music'] = rel
        store.save(pid)
    return ok(file=rel)


@app.post('/api/projects/{pid}/export')
async def export(pid: str, req: Request):
    body = await req.json() if (await req.body()) else {}
    with lock:
        p = proj(pid)
        if 'music_volume' in body:
            p['export']['music_volume'] = float(body['music_volume'])
        if body.get('remove_music'):
            p['export']['music'] = None
        p['stage'] = max(p['stage'], 5)
        store.save(pid)
    return ok(started=start_export(store, pid, store.settings.get('aspect', '16:9')))
