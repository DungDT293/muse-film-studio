"""Client for the useapi.net Muse API (third party, not affiliated with Meta).

Docs: https://useapi.net/docs/api-muse-v1
Rules kept from the official examples (github.com/useapi/muse-api):
- A POST that got no answer at all is never sent again automatically (it may already be running and charged).
- 429 / 503 mean nothing was made: safe to send again after a pause.
- GETs (job, chat, account) and uploads are free and safe to repeat.
"""
import json
import os
import time
import urllib.error
import urllib.parse
import urllib.request

BASE = os.environ.get('MUSE_API_BASE', 'https://api.useapi.net/v1/muse').rstrip('/')
# api.useapi.net's Cloudflare edge rejects urllib's default User-Agent.
UA = 'Mozilla/5.0 (compatible; muse-film-studio/1.0)'
RETRY_SLEEP = 30
POST_RETRIES = 6
GET_RETRIES = 8


class MuseError(Exception):
    def __init__(self, status, message, data=None):
        super().__init__(f'HTTP {status}: {message}')
        self.status = status
        self.message = message
        self.data = data or {}


class NoAnswer(Exception):
    """A POST got no answer: it may have been accepted, so it must not be resent automatically."""


def enc(value):
    return urllib.parse.quote(str(value), safe='')


def error_of(status, data):
    err = data.get('error') if isinstance(data, dict) else None
    if isinstance(err, dict):
        return err.get('code', status), err.get('message') or json.dumps(data)
    if isinstance(err, str):
        return status, err
    return status, json.dumps(data)[:500]


class Muse:
    def __init__(self, token, email, log=print):
        self.token = token
        self.email = email
        self.log = log

    # ---- low level -------------------------------------------------------
    def _req(self, method, path, body=None, raw=None, ctype='application/json', timeout=120):
        headers = {'Accept': 'application/json', 'Authorization': f'Bearer {self.token}', 'User-Agent': UA}
        data = None
        if raw is not None:
            data = raw
            headers['Content-Type'] = ctype
        elif body is not None:
            data = json.dumps(body).encode('utf-8')
            headers['Content-Type'] = 'application/json'
        req = urllib.request.Request(f'{BASE}/{path}', data=data, method=method, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                status, hdrs, text = r.status, r.headers, r.read().decode('utf-8', 'replace')
        except urllib.error.HTTPError as e:
            status, hdrs, text = e.code, e.headers, e.read().decode('utf-8', 'replace')
        try:
            parsed = json.loads(text) if text else {}
        except ValueError:
            parsed = {'error': text}
        return status, hdrs, parsed

    def _post(self, path, body=None, raw=None, ctype='application/json', idempotent=False):
        for attempt in range(1, POST_RETRIES + 1):
            try:
                status, hdrs, data = self._req('POST', path, body, raw, ctype)
            except Exception as e:  # network error: unclear whether accepted
                if idempotent and attempt < POST_RETRIES:
                    time.sleep(10)
                    continue
                raise NoAnswer(f'POST {path}: không nhận được phản hồi ({e}). Có thể yêu cầu đã được nhận nên không gửi lại tự động.')
            if 200 <= status < 300:
                return data
            _, msg = error_of(status, data)
            if status in (429, 503) and attempt < POST_RETRIES:
                try:
                    wait = int(hdrs.get('retry-after') or 0) or RETRY_SLEEP
                except (TypeError, ValueError):
                    wait = RETRY_SLEEP
                self.log(f'POST {path}: HTTP {status}, thử lại sau {wait}s ({msg})')
                time.sleep(wait)
                continue
            raise MuseError(status, msg, data)

    def _get(self, path):
        last = None
        for _ in range(GET_RETRIES):
            try:
                status, _, data = self._req('GET', path)
            except Exception as e:
                last = str(e)
                time.sleep(8)
                continue
            if status == 200:
                return data
            _, msg = error_of(status, data)
            if status == 429 or status >= 500:
                last = f'HTTP {status}: {msg}'
                time.sleep(8)
                continue
            raise MuseError(status, msg, data)
        raise MuseError(0, f'GET {path}: không đọc được sau {GET_RETRIES} lần ({last})')

    # ---- account ---------------------------------------------------------
    def account(self):
        return self._get(f'accounts/{enc(self.email)}')

    # ---- assets ----------------------------------------------------------
    def upload(self, path_or_bytes, mime):
        raw = path_or_bytes if isinstance(path_or_bytes, (bytes, bytearray)) else open(path_or_bytes, 'rb').read()
        data = self._post(f'assets?email={enc(self.email)}', raw=raw, ctype=mime, idempotent=True)
        return data['assetId']

    def download(self, asset_id, dest):
        tmp = dest + '.part'
        last = None
        for _ in range(4):
            req = urllib.request.Request(f'{BASE}/assets/{enc(asset_id)}',
                                         headers={'Authorization': f'Bearer {self.token}', 'User-Agent': UA})
            try:
                with urllib.request.urlopen(req, timeout=300) as r, open(tmp, 'wb') as f:
                    while True:
                        chunk = r.read(1 << 20)
                        if not chunk:
                            break
                        f.write(chunk)
                os.replace(tmp, dest)
                return dest
            except urllib.error.HTTPError as e:
                last = f'HTTP {e.code}'
                if e.code not in (429, 500, 502, 503, 504):
                    break
            except Exception as e:
                last = str(e)
            if os.path.exists(tmp):
                os.remove(tmp)
            time.sleep(8)
        raise MuseError(0, f'Không tải được file {asset_id}: {last}')

    # ---- jobs ------------------------------------------------------------
    def submit(self, kind, prompt, inputs=None):
        body = {'prompt': prompt, 'email': self.email, 'async': True}
        body.update(inputs or {})
        data = self._post(f'jobs/{kind}', body)
        return data['jobid']

    def job(self, jobid):
        return self._get(f'jobs/{enc(jobid)}')

    # ---- chats -----------------------------------------------------------
    def chat_start(self, message, files=None):
        body = {'message': message, 'email': self.email}
        if files:
            body['files'] = files
        return self._post('chats', body)['chatId']

    def chat_get(self, chat_id):
        return self._get(f'chats/{enc(chat_id)}')

    def chat_approve(self, chat_id, approval_id, decision):
        return self._post(f'chats/{enc(chat_id)}/approvals/{enc(approval_id)}', {'decision': decision})

    def run_chat(self, chat_id, max_seconds=900, poll=8):
        """Poll a chat until Muse finished answering. Every permission request is denied:
        the studio only needs text answers."""
        start = time.time()
        answered = set()
        while True:
            time.sleep(poll)
            chat = self.chat_get(chat_id)
            pending = chat.get('pendingApprovals') or []
            for ap in pending:
                aid = ap.get('approvalId')
                if aid and aid not in answered:
                    answered.add(aid)
                    try:
                        self.chat_approve(chat_id, aid, 'deny')
                    except Exception as e:
                        self.log(f'chat {chat_id}: không trả lời được yêu cầu cấp quyền: {e}')
            messages = chat.get('messages') or []
            if (chat.get('status') in ('completed', 'interrupted', 'failed') and not pending
                    and messages and messages[-1].get('role') == 'assistant'):
                return chat
            if time.time() - start > max_seconds:
                raise MuseError(504, f'Chat {chat_id} chưa xong sau {max_seconds // 60} phút')


def assistant_text(chat):
    texts = [m.get('text') for m in chat.get('messages', []) if m.get('role') == 'assistant' and m.get('text')]
    return texts[-1] if texts else ''
