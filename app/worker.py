"""Background queue: script parsing chats, reference images, keyframes and clips.

State lives in project.json, the queue only holds keys, so a restart picks up where it stopped:
a job that was already sent keeps its jobid and is only polled again, never resent.
"""
import os
import queue
import re
import threading
import time
from datetime import datetime, timezone

from . import prompts as P
from .muse import Muse, MuseError, NoAnswer, assistant_text, error_of
from .store import lock, new_slot, now, slugify

MAX_THREADS = 8
JOB_POLL = float(os.environ.get('STUDIO_POLL', 10))
MEDIA_KINDS = ('char', 'loc', 'keyframe', 'video')


class BuildError(Exception):
    pass


class Worker:
    def __init__(self, store):
        self.store = store
        self.q = queue.Queue()
        self.inflight = set()
        self.cv = threading.Condition()
        self.active = 0
        self.paused = False
        self.pause_reason = ''
        self.resets_at = None

    # ------------------------------------------------------------------
    def start(self):
        for _ in range(MAX_THREADS):
            threading.Thread(target=self._loop, daemon=True).start()
        threading.Thread(target=self._monitor, daemon=True).start()
        self.recover()

    def status(self):
        return {'paused': self.paused, 'reason': self.pause_reason, 'resets_at': self.resets_at,
                'queued': self.q.qsize(), 'active': self.active}

    def client(self):
        s = self.store.settings
        if not s.get('token') or not s.get('email'):
            raise BuildError('Chưa nhập token useapi.net và email tài khoản Muse trong Cài đặt.')
        return Muse(s['token'], s['email'], log=lambda m: None)

    def enqueue(self, pid, kind, item=None, status='queued'):
        key = (pid, kind, item)
        with lock:
            p = self.store.get(pid)
            if not p:
                return False
            target = self._target(p, kind, item)
            if target is None:
                return False
            if key in self.inflight:
                return False
            if target.get('status') != 'running':
                target['status'] = status
                target['error'] = None
            self.store.save(pid)
        self.inflight.add(key)
        self.q.put(key)
        return True

    def _target(self, p, kind, item):
        if kind == 'bible':
            return p['parse']['bible']
        if kind == 'scene':
            sc = p['parse']['scenes']
            return sc[item] if 0 <= item < len(sc) else None
        return self.store.slot(p, kind, item)

    def recover(self):
        with lock:
            pending = []
            for pid, p in self.store.projects.items():
                if p['parse']['bible'].get('status') in ('queued', 'running', 'waiting_quota'):
                    pending.append((pid, 'bible', None))
                for i, sc in enumerate(p['parse']['scenes']):
                    if sc.get('status') in ('queued', 'running', 'waiting_quota'):
                        pending.append((pid, 'scene', i))
                for kind, items in (('char', p['characters']), ('loc', p['locations'])):
                    for it in items:
                        if (it.get('ref') or {}).get('status') in ('queued', 'running', 'waiting_quota'):
                            pending.append((pid, kind, it['id']))
                for s in p['shots']:
                    for kind in ('keyframe', 'video'):
                        if (s.get(kind) or {}).get('status') in ('queued', 'running', 'waiting_quota'):
                            pending.append((pid, kind, s['id']))
                if p['export'].get('status') == 'running':
                    p['export']['status'] = 'error'
                    p['export']['error'] = 'Ứng dụng đã tắt giữa chừng. Bấm Ghép phim lại.'
                    self.store.save(pid)
        for key in pending:
            self.enqueue(*key)

    # ------------------------------------------------------------------
    def _loop(self):
        while True:
            key = self.q.get()
            with self.cv:
                while self.active >= int(self.store.settings.get('concurrency') or 4):
                    self.cv.wait(timeout=5)
                self.active += 1
            again = None
            try:
                again = self._run(key)
            except Exception as e:  # never let a thread die
                self._fail(key, f'Lỗi không mong đợi: {e!r}')
            finally:
                with self.cv:
                    self.active -= 1
                    self.cv.notify_all()
                self.inflight.discard(key)
            if again:
                delay, = again
                threading.Timer(delay, lambda k=key: self.enqueue(*k)).start()

    def _fail(self, key, message):
        pid, kind, item = key
        with lock:
            p = self.store.get(pid)
            t = p and self._target(p, kind, item)
            if t is not None:
                t['status'] = 'error'
                t['error'] = message
                self.store.save(pid)
        self.store.log(pid, f'{kind} {item or ""}: {message}')

    def _pause(self, reason, muse=None):
        self.paused = True
        self.pause_reason = reason
        try:
            acc = (muse or self.client()).account()
            self.resets_at = (acc.get('quota') or {}).get('resetsAt')
        except Exception:
            pass

    def resume(self):
        self.paused = False
        self.pause_reason = ''
        with lock:
            keys = []
            for pid, p in self.store.projects.items():
                if p['parse']['bible'].get('status') == 'waiting_quota':
                    keys.append((pid, 'bible', None))
                for i, sc in enumerate(p['parse']['scenes']):
                    if sc.get('status') == 'waiting_quota':
                        keys.append((pid, 'scene', i))
                for kind, items in (('char', p['characters']), ('loc', p['locations'])):
                    for it in items:
                        if (it.get('ref') or {}).get('status') == 'waiting_quota':
                            keys.append((pid, kind, it['id']))
                for s in p['shots']:
                    for kind in ('keyframe', 'video'):
                        if (s.get(kind) or {}).get('status') == 'waiting_quota':
                            keys.append((pid, kind, s['id']))
        for k in keys:
            self.enqueue(*k)
        return len(keys)

    def _monitor(self):
        """While paused for the weekly allowance, check the account every 10 minutes after resetsAt."""
        while True:
            time.sleep(60)
            if not self.paused:
                continue
            due = True
            if self.resets_at:
                try:
                    t = datetime.fromisoformat(self.resets_at.replace('Z', '+00:00'))
                    due = datetime.now(timezone.utc) >= t
                except ValueError:
                    due = True
            if not due:
                continue
            try:
                acc = self.client().account()
                q = acc.get('quota') or {}
                if acc.get('health', 'OK') == 'OK' and q.get('quotaStatus', 'SUFFICIENT') == 'SUFFICIENT':
                    self.resume()
                else:
                    self.resets_at = q.get('resetsAt') or self.resets_at
            except Exception:
                pass
            time.sleep(540)

    # ------------------------------------------------------------------
    def _run(self, key):
        pid, kind, item = key
        if not self.store.get(pid):
            return None
        if kind == 'bible':
            return self._chat_task(pid, kind, None)
        if kind == 'scene':
            return self._chat_task(pid, kind, item)
        return self._media(pid, kind, item)

    def _handle_api_error(self, key, e, target_lock_fn, muse=None):
        """Shared handling of MuseError for chats and jobs. Returns the re-enqueue tuple or None."""
        pid, kind, item = key
        if e.status == 412:
            self._pause('Hết hạn mức tuần của tài khoản Muse.', muse)
            target_lock_fn('waiting_quota', 'Đang chờ hạn mức tuần mới.')
            self.store.log(pid, 'Hết hạn mức tuần Muse: tạm dừng, sẽ tự chạy tiếp khi hạn mức được làm mới.')
            return None
        if e.status == 596:
            self._pause('Tài khoản Muse cần đăng nhập lại (kiểm tra bảo mật của Meta). Đăng nhập muse.ai rồi thêm lại tài khoản trên useapi.net.', muse)
            target_lock_fn('waiting_quota', self.pause_reason)
            return None
        if e.status == 403:
            target_lock_fn('error', f'Muse từ chối: {e.message}. Hãy sửa prompt rồi làm lại.')
            return None
        if e.status == 401:
            target_lock_fn('error', 'Token useapi.net không đúng.')
            return None
        target_lock_fn('error', str(e))
        return None

    # ---- chats (script parsing) ---------------------------------------
    def _chat_task(self, pid, kind, item):
        key = (pid, kind, item)

        def set_state(status, error=None):
            with lock:
                t = self._target(self.store.get(pid), kind, item)
                t['status'] = status
                t['error'] = error
                self.store.save(pid)

        if self.paused:
            set_state('waiting_quota', 'Đang chờ hạn mức tuần mới.')
            return None
        try:
            muse = self.client()
        except BuildError as e:
            set_state('error', str(e))
            return None
        with lock:
            p = self.store.get(pid)
            t = self._target(p, kind, item)
            t['status'] = 'running'
            chat_id = t.get('chatId')
            if kind == 'bible':
                message = P.bible_prompt(p['title'], p['script'])
            else:
                message = P.shots_prompt({'characters': p['characters'], 'locations': p['locations']}, item, t)
            if t.get('tries'):
                message += P.retry_suffix()
            self.store.save(pid)
        try:
            if not chat_id:
                chat_id = muse.chat_start(message)
                with lock:
                    self._target(self.store.get(pid), kind, item)['chatId'] = chat_id
                    self.store.save(pid)
            chat = muse.run_chat(chat_id, poll=min(8, JOB_POLL))
        except MuseError as e:
            with lock:
                self._target(self.store.get(pid), kind, item)['chatId'] = None if e.status != 504 else chat_id
            return self._handle_api_error(key, e, set_state, muse)
        except NoAnswer as e:
            set_state('error', str(e))
            return None

        data = P.extract_json(assistant_text(chat))
        ok = False
        with lock:
            p = self.store.get(pid)
            t = self._target(p, kind, item)
            if kind == 'bible' and isinstance(data, dict) and data.get('characters'):
                self._apply_bible(p, data)
                t['status'], t['error'] = 'done', None
                p['stage'] = max(p['stage'], 2)
                ok = True
            elif kind == 'scene' and isinstance(data, dict) and isinstance(data.get('shots'), list) and data['shots']:
                t['shots'] = [self._norm_shot(p, s) for s in data['shots'] if isinstance(s, dict)]
                t['status'], t['error'] = 'done', None
                self._merge_scene(p, item)
                ok = True
            if not ok:
                t['tries'] = t.get('tries', 0) + 1
                t['chatId'] = None
                if t['tries'] < 3:
                    t['status'] = 'queued'
                else:
                    t['status'] = 'error'
                    t['error'] = 'Muse không trả về JSON hợp lệ sau 3 lần. Câu trả lời cuối: ' + assistant_text(chat)[:300]
            self.store.save(pid)
        if ok:
            self.store.log(pid, 'Đã phân tích nhân vật và bối cảnh.' if kind == 'bible'
                           else f'Đã chia shot cho cảnh {item + 1}.')
            return None
        return (5,) if t['status'] == 'queued' else None

    @staticmethod
    def _uid(base, used):
        base = slugify(base or 'x')
        uid, i = base, 2
        while uid in used:
            uid, i = f'{base}-{i}', i + 1
        used.add(uid)
        return uid

    def _apply_bible(self, p, data):
        used = set()
        chars = []
        for c in data.get('characters', []):
            if not isinstance(c, dict) or not c.get('name'):
                continue
            cid = self._uid(c.get('id') or c['name'], used)
            outs, oused = [], set()
            for o in c.get('outfits') or []:
                if isinstance(o, dict) and o.get('description'):
                    outs.append({'id': self._uid(o.get('id') or 'o', oused), 'label': o.get('label', ''),
                                 'description': o['description']})
            chars.append({'id': cid, 'source_id': c.get('id'), 'name': c['name'], 'age': c.get('age'),
                          'gender': c.get('gender', ''), 'appearance': c.get('appearance', ''),
                          'voice': c.get('voice', ''), 'outfits': outs, 'approved': False, 'ref': new_slot()})
        used = set()
        locs = []
        for l in data.get('locations', []):
            if not isinstance(l, dict) or not l.get('name'):
                continue
            locs.append({'id': self._uid(l.get('id') or l['name'], used), 'source_id': l.get('id'),
                         'name': l['name'], 'description': l.get('description', ''),
                         'time_of_day': l.get('time_of_day', ''), 'approved': False, 'ref': new_slot()})
        p['characters'], p['locations'] = chars, locs

    def _norm_shot(self, p, s):
        cids = {c['id'] for c in p['characters']}
        lids = {l['id'] for l in p['locations']}
        chars = []
        for e in s.get('characters') or []:
            if isinstance(e, str):
                e = {'id': e}
            if isinstance(e, dict) and e.get('id') in cids and e['id'] not in [x['id'] for x in chars]:
                chars.append({'id': e['id'], 'outfit': e.get('outfit') or ''})
        dlg = []
        for d in s.get('dialogue') or []:
            if isinstance(d, dict) and (d.get('line') or '').strip():
                dlg.append({'speaker': d.get('speaker', ''), 'emotion': d.get('emotion', ''), 'line': d['line'].strip()})
        return {'location': s.get('location') if s.get('location') in lids else (s.get('location') or ''),
                'characters': chars, 'camera': s.get('camera', ''), 'action': s.get('action', ''),
                'dialogue': dlg, 'sound': s.get('sound', '')}

    def _merge_scene(self, p, idx):
        """Put the scene's new shots in place of its old ones, keeping scene order."""
        sc = p['parse']['scenes'][idx]
        p.setdefault('next_shot', 1)
        new = []
        others = [s for s in p['shots'] if s.get('scene') != idx]
        taken = {s['id'] for s in others}
        for k, s in enumerate(sc['shots'], 1):
            sid = f'c{idx + 1:02d}-{k:02d}'
            while sid in taken:
                sid += 'b'
            taken.add(sid)
            shot = dict(s)
            shot.update({'id': sid, 'scene': idx, 'scene_title': sc['title'], 'skip': False,
                         'trim_start': 0, 'trim_end': 0, 'keyframe': new_slot(), 'video': new_slot()})
            new.append(shot)
        before = [s for s in others if s.get('scene', 0) < idx]
        after = [s for s in others if s.get('scene', 0) > idx]
        p['shots'] = before + new + after
        if all(x.get('status') == 'done' for x in p['parse']['scenes']):
            p['stage'] = max(p['stage'], 3)

    # ---- media jobs ----------------------------------------------------
    def build(self, p, kind, item):
        s = self.store.settings
        if kind == 'char':
            c = self.store.find(p['characters'], item)
            slot = c['ref']
            prompt, inputs, job = P.character_ref_prompt(c, s), {}, 'image'
        elif kind == 'loc':
            l = self.store.find(p['locations'], item)
            slot = l['ref']
            prompt, inputs, job = P.location_ref_prompt(l, s), {}, 'image'
        else:
            shot = self.store.find(p['shots'], item)
            slot = shot[kind]
            if kind == 'keyframe':
                prompt, inputs = P.keyframe_job(p, shot, s)
                job = 'image'
            else:
                kf = P.selected_asset(shot.get('keyframe')) if s.get('use_keyframe') else None
                prompt, inputs = P.video_job(p, shot, s, kf)
                job = 'video'
        if (slot.get('prompt_override') or '').strip():
            prompt = slot['prompt_override'].strip()
        if not P.referenced_inputs_ok(prompt, inputs):
            raise BuildError('Prompt nhắc tới image_N không có trong ảnh tham chiếu của shot này. '
                             f'Ảnh đang gửi: {", ".join(inputs) or "không có"}.')
        return job, prompt, inputs

    def _media(self, pid, kind, item):
        key = (pid, kind, item)

        def set_state(status, error=None):
            with lock:
                sl = self.store.slot(self.store.get(pid), kind, item)
                sl['status'] = status
                sl['error'] = error
                if status != 'running':
                    sl['jobid'] = None
                self.store.save(pid)

        with lock:
            p = self.store.get(pid)
            slot = self.store.slot(p, kind, item)
            if slot is None:
                return None
            jobid = slot.get('jobid')
            if not jobid:
                if self.paused:
                    slot['status'], slot['error'] = 'waiting_quota', 'Đang chờ hạn mức tuần mới.'
                    self.store.save(pid)
                    return None
                try:
                    job_kind, prompt, inputs = self.build(p, kind, item)
                except BuildError as e:
                    slot['status'], slot['error'] = 'error', str(e)
                    self.store.save(pid)
                    return None
                except Exception as e:
                    slot['status'], slot['error'] = 'error', f'Không tạo được prompt: {e!r}'
                    self.store.save(pid)
                    return None
                slot['pending'] = {'job': job_kind, 'prompt': prompt, 'inputs': inputs}
            slot['status'], slot['error'] = 'running', None
            self.store.save(pid)
            pending = slot['pending']
        try:
            muse = self.client()
        except BuildError as e:
            set_state('error', str(e))
            return None

        if not jobid:
            try:
                jobid = muse.submit(pending['job'], pending['prompt'], pending['inputs'])
            except MuseError as e:
                if e.status == 400:
                    set_state('error', f'Muse không nhận yêu cầu (400): {e.message}')
                    return None
                return self._handle_api_error(key, e, set_state, muse)
            except NoAnswer as e:
                set_state('error', str(e))
                return None
            with lock:
                sl = self.store.slot(self.store.get(pid), kind, item)
                sl['jobid'] = jobid
                sl['submitted'] = now()
                self.store.save(pid)

        # Poll until the job leaves "started"
        start = time.time()
        while True:
            time.sleep(JOB_POLL)
            try:
                job = muse.job(jobid)
            except MuseError as e:
                set_state('error', f'Không đọc được job {jobid}: {e}')
                return None
            if job.get('status') not in ('started', 'created', 'queued', 'running'):
                break
            if time.time() - start > 1800:
                with lock:
                    sl = self.store.slot(self.store.get(pid), kind, item)
                    sl['status'], sl['error'] = 'error', f'Job {jobid} chạy quá 30 phút. Bấm Làm lại để thử lại.'
                    sl['jobid'] = None
                    self.store.save(pid)
                return None

        if job.get('status') == 'completed':
            want = 'video' if kind == 'video' else 'image'
            assets = (job.get('result') or {}).get('assets') or []
            asset = next((a for a in assets if a.get('type') == want), None)
            if not asset:
                set_state('error', f'Job xong nhưng không có file {want}. Muse nói: {(job.get("result") or {}).get("text", "")[:200]}')
                return None
            folder = {'char': 'refs', 'loc': 'refs', 'keyframe': 'keyframes', 'video': 'clips'}[kind]
            with lock:
                n = len(self.store.slot(self.store.get(pid), kind, item)['takes']) + 1
            mime = asset.get('mime') or ''
            ext = '.mp4' if want == 'video' else ('.png' if 'png' in mime else '.jpg' if 'jpeg' in mime else '.webp')
            rel = f'{folder}/{kind}-{item}-t{n}{ext}'
            try:
                muse.download(asset['assetId'], self.store.dir(pid, rel))
            except MuseError as e:
                rel = None
                self.store.log(pid, f'{kind} {item}: tạo xong nhưng chưa tải được file ({e}). Bấm Tải lại.')
            then_video = False
            with lock:
                p = self.store.get(pid)
                sl = self.store.slot(p, kind, item)
                sl['takes'].append({'assetId': asset['assetId'], 'file': rel, 'prompt': pending['prompt'],
                                    'text': (job.get('result') or {}).get('text', ''), 'created': now()})
                sl['selected'] = len(sl['takes']) - 1
                sl['status'], sl['error'], sl['jobid'], sl['attempts'] = 'done', None, None, 0
                sl.pop('pending', None)
                if kind == 'keyframe' and sl.pop('then_video', False):
                    then_video = True
                if kind in ('char', 'loc'):
                    it = self.store.find(p['characters'] if kind == 'char' else p['locations'], item)
                    it['approved'] = False
                self.store.save(pid)
            if then_video:
                self.enqueue(pid, 'video', item)
            return None

        code, message = error_of(0, job)
        with lock:
            sl = self.store.slot(self.store.get(pid), kind, item)
            sl['jobid'] = None
            attempts = sl.get('attempts', 0)
            if code in (503, 429) and attempts < 3:
                sl['attempts'] = attempts + 1
                sl['status'] = 'queued'
                self.store.save(pid)
                return (60 if code == 429 else 15,)
            self.store.save(pid)
        if code == 504:
            set_state('error', f'Muse không xong kịp giờ (504), có thể vẫn đã tạo file. Job {jobid}. '
                               'Kiểm tra thư viện Muse trước khi bấm Làm lại.')
            return None
        if code == 502:
            set_state('error', f'Muse tạo file nhưng API không đọc được (502). Báo job {jobid} cho useapi.net.')
            return None
        return self._handle_api_error(key, MuseError(code, message), set_state, muse)

    # ---- user actions --------------------------------------------------
    def produce(self, pid):
        """Queue every shot that has no clip yet."""
        count = 0
        use_kf = self.store.settings.get('use_keyframe')
        with lock:
            p = self.store.get(pid)
            todo = []
            for s in p['shots']:
                if s.get('skip'):
                    continue
                v, kf = s['video'], s['keyframe']
                if v.get('selected') is not None or v.get('status') in ('queued', 'running'):
                    continue
                if use_kf and kf.get('selected') is None:
                    if kf.get('status') in ('queued', 'running'):
                        continue
                    kf['then_video'] = True
                    todo.append(('keyframe', s['id']))
                else:
                    todo.append(('video', s['id']))
            p['stage'] = max(p['stage'], 4)
            self.store.save(pid)
        for kind, sid in todo:
            if self.enqueue(pid, kind, sid):
                count += 1
        return count
