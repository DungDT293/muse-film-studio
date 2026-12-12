"""A fake useapi.net Muse API for testing the studio without spending Muse allowance.

Run:  python -m uvicorn tests.mock_useapi:app --port 9911
Then start the studio with MUSE_API_BASE=http://127.0.0.1:9911/v1/muse
"""
import hashlib
import json
import os
import re
import subprocess
import tempfile
import threading
import time
import uuid

from fastapi import FastAPI, HTTPException, Request
from fastapi.responses import FileResponse, JSONResponse

app = FastAPI()
DIR = tempfile.mkdtemp(prefix='mockmuse-')
STATE = {'percent': 0, 'jobs': {}, 'chats': {}, 'assets': {}, 'fail_next_job': 1, 'limit': 100}
LOCK = threading.Lock()


def ffmpeg():
    try:
        import imageio_ffmpeg
        return imageio_ffmpeg.get_ffmpeg_exe()
    except Exception:
        return 'ffmpeg'


def make_file(kind, seed):
    color = '#%06x' % (int(hashlib.md5(seed.encode()).hexdigest()[:6], 16))
    if kind == 'image':
        path = os.path.join(DIR, f'{uuid.uuid4().hex}.png')
        subprocess.run([ffmpeg(), '-y', '-loglevel', 'error', '-f', 'lavfi', '-i', f'color=c={color}:s=640x360', '-frames:v', '1', path], check=True)
        return path, 'image/png'
    path = os.path.join(DIR, f'{uuid.uuid4().hex}.mp4')
    subprocess.run([ffmpeg(), '-y', '-loglevel', 'error', '-f', 'lavfi', '-i', f'color=c={color}:s=1280x720:d=3',
                    '-f', 'lavfi', '-i', 'sine=f=440:d=3', '-c:v', 'libx264', '-preset', 'ultrafast', '-c:a', 'aac',
                    '-shortest', path], check=True)
    return path, 'video/mp4'


def auth(req):
    if not req.headers.get('authorization', '').startswith('Bearer '):
        raise HTTPException(401, 'no token')


@app.get('/v1/muse/accounts/{email}')
def account(email: str, request: Request):
    auth(request)
    return {'email': email, 'health': 'OK', 'quota': {'tier': 'HATCH_FREE', 'percentUsed': STATE['percent'],
            'resetsAt': '2026-12-19T00:00:00Z', 'quotaStatus': 'SUFFICIENT' if STATE['percent'] < STATE['limit'] else 'EXHAUSTED'}}


@app.post('/v1/muse/assets')
async def upload(request: Request):
    auth(request)
    data = await request.body()
    aid = 'up-' + hashlib.md5(data).hexdigest()[:10]
    path = os.path.join(DIR, aid)
    open(path, 'wb').write(data)
    STATE['assets'][aid] = (path, request.headers.get('content-type'))
    return {'assetId': aid, 'mime': request.headers.get('content-type'), 'bytes': len(data)}


@app.post('/v1/muse/jobs/{kind}')
async def job(kind: str, request: Request):
    auth(request)
    body = await request.json()
    for k, v in body.items():
        if re.fullmatch(r'(image|video|audio)_\d', k) and v not in STATE['assets']:
            return JSONResponse({'error': f'{k}: asset {v} not found'}, status_code=404)
    named = set(re.findall(r'\b((?:image|video|audio)_\d)\b', body['prompt']))
    if not named.issubset(body.keys()):
        return JSONResponse({'error': f'prompt names {named - set(body)} not passed'}, status_code=400)
    cost = 3 if kind == 'video' else 1
    with LOCK:
        if STATE['percent'] + cost > STATE['limit']:
            return JSONResponse({'error': 'weekly allowance used up'}, status_code=412)
        STATE['percent'] += cost
        fail = STATE['fail_next_job'] > 0 and kind == 'video'
        if fail:
            STATE['fail_next_job'] -= 1
    jobid = f'j{uuid.uuid4().hex[:10]}-bot:muse'
    STATE['jobs'][jobid] = {'status': 'started', 'kind': kind, 'prompt': body['prompt'], 'fail': fail, 'at': time.time()}
    return {'jobid': jobid, 'status': 'started'}


@app.get('/v1/muse/jobs/{jobid}')
def get_job(jobid: str, request: Request):
    auth(request)
    j = STATE['jobs'].get(jobid)
    if not j:
        raise HTTPException(404)
    if j['status'] == 'started' and time.time() - j['at'] > 2:
        if j['fail']:
            j['status'] = 'failed'
            j['error'] = {'code': 503, 'message': 'the video worker glitched out before it rendered anything'}
        else:
            path, mime = make_file(j['kind'], j['prompt'])
            aid = 'gen-' + uuid.uuid4().hex[:10]
            STATE['assets'][aid] = (path, mime)
            j['status'] = 'completed'
            j['result'] = {'text': 'Done. 10 seconds, 16:9 landscape' if j['kind'] == 'video' else 'Done.',
                           'assets': [{'assetId': aid, 'type': j['kind'], 'mime': mime, 'origin': 'generated'}]}
    out = {'jobid': jobid, 'status': j['status']}
    if 'result' in j:
        out['result'] = j['result']
    if 'error' in j:
        out['error'] = j['error']
    return out


@app.get('/v1/muse/assets/{aid}')
def get_asset(aid: str, request: Request):
    auth(request)
    if aid not in STATE['assets']:
        raise HTTPException(404)
    path, mime = STATE['assets'][aid]
    return FileResponse(path, media_type=mime or 'application/octet-stream')


def fake_reply(message):
    if 'SCREENPLAY:' in message:
        script = message.split('SCREENPLAY:', 1)[1]
        names = sorted(set(re.findall(r'^([A-Z][A-Z]+):', script, re.M)))
        locs = []
        for m in re.finditer(r'^SCENE\s+\d+\s*[—-]\s*(.+?)\s*[—-]\s*(\w+)\s*$', script, re.M):
            name = m.group(1).title()
            if name not in [l['name'] for l in locs]:
                locs.append({'id': name.lower().replace(' ', '-'), 'name': name, 'description': f'A {name.lower()}.',
                             'time_of_day': m.group(2).lower()})
        return json.dumps({'characters': [{'id': n.lower(), 'name': n.title(), 'age': 40, 'gender': 'woman',
                                           'appearance': 'oval face, brown hair', 'voice': 'warm',
                                           'outfits': [{'id': 'day1', 'label': 'Day 1', 'description': 'blue coat'}]}
                                          for n in names], 'locations': locs})
    if 'SCENE' in message and 'shot list' in message:
        scene = message.split('\nSCENE ', 1)[1]
        loc_ids = re.findall(r'^- (\S+) = ', message.split('Locations (use these ids):', 1)[1], re.M)
        heading = scene.split('\n', 2)[1] if '\n' in scene else ''
        loc = next((l for l in loc_ids if l.replace('-', ' ') in heading.lower()), loc_ids[0] if loc_ids else '')
        shots = []
        for m in re.finditer(r'^([A-Z][A-Z]+):\s*(.+)$', scene, re.M):
            shots.append({'location': loc, 'characters': [{'id': m.group(1).lower(), 'outfit': 'day1'}],
                          'camera': 'medium close-up', 'action': f'{m.group(1).title()} speaks.',
                          'dialogue': [{'speaker': m.group(1).lower(), 'emotion': 'warm', 'line': m.group(2)}],
                          'sound': 'room tone'})
        return '```json\n' + json.dumps({'shots': shots}) + '\n```'
    return 'I am not sure.'


@app.post('/v1/muse/chats')
async def chat(request: Request):
    auth(request)
    body = await request.json()
    cid = 'c' + uuid.uuid4().hex[:10]
    STATE['chats'][cid] = {'at': time.time(), 'message': body['message']}
    return {'chatId': cid}


@app.get('/v1/muse/chats/{cid}')
def get_chat(cid: str, request: Request):
    auth(request)
    c = STATE['chats'][cid]
    if time.time() - c['at'] < 1:
        return {'chatId': cid, 'status': 'running', 'messages': [{'role': 'user', 'text': c['message']}]}
    return {'chatId': cid, 'status': 'completed', 'pendingApprovals': [],
            'messages': [{'role': 'user', 'text': c['message']}, {'role': 'assistant', 'text': fake_reply(c['message'])}]}


@app.post('/v1/muse/_set')
async def set_state(request: Request):
    STATE.update(await request.json())
    return {k: v for k, v in STATE.items() if k in ('percent', 'limit', 'fail_next_job')}
