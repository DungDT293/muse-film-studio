"""Projects live in projects/<id>/project.json, next to their media. One global lock guards every change."""
import json
import os
import re
import shutil
import threading
import time
import unicodedata

from .prompts import DEFAULT_STYLE

ROOT = os.environ.get('STUDIO_DATA', os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), 'data'))
PROJECTS = os.path.join(ROOT, 'projects')
SETTINGS_FILE = os.path.join(ROOT, 'settings.json')

DEFAULT_SETTINGS = {
    'token': '',
    'email': '',
    'aspect': '16:9',
    'style': DEFAULT_STYLE,
    'use_keyframe': True,
    'concurrency': 4,
}

lock = threading.RLock()


def now():
    return time.strftime('%Y-%m-%d %H:%M:%S')


def new_slot():
    return {'status': 'idle', 'jobid': None, 'error': None, 'attempts': 0, 'takes': [], 'selected': None,
            'prompt_override': ''}


def slugify(text):
    text = unicodedata.normalize('NFKD', text).encode('ascii', 'ignore').decode()
    text = re.sub(r'[^a-zA-Z0-9]+', '-', text).strip('-').lower()
    return text[:50] or 'phim'


class Store:
    def __init__(self):
        os.makedirs(PROJECTS, exist_ok=True)
        self.projects = {}
        self.settings = dict(DEFAULT_SETTINGS)
        if os.path.exists(SETTINGS_FILE):
            with open(SETTINGS_FILE, encoding='utf-8') as f:
                self.settings.update(json.load(f))
        for pid in sorted(os.listdir(PROJECTS)):
            path = os.path.join(PROJECTS, pid, 'project.json')
            if os.path.exists(path):
                with open(path, encoding='utf-8') as f:
                    self.projects[pid] = json.load(f)

    # ---- settings --------------------------------------------------------
    def save_settings(self, values):
        with lock:
            for k in DEFAULT_SETTINGS:
                if k in values and values[k] is not None:
                    if k == 'token' and values[k] == '':
                        continue  # empty field in the form keeps the saved token
                    self.settings[k] = values[k]
            self.settings['concurrency'] = max(1, min(8, int(self.settings.get('concurrency') or 4)))
            tmp = SETTINGS_FILE + '.tmp'
            with open(tmp, 'w', encoding='utf-8') as f:
                json.dump(self.settings, f, indent=2, ensure_ascii=False)
            os.replace(tmp, SETTINGS_FILE)

    def public_settings(self):
        s = dict(self.settings)
        tok = s.pop('token', '')
        s['has_token'] = bool(tok)
        s['token_hint'] = (tok[:5] + '…' + tok[-4:]) if len(tok) > 12 else ''
        return s

    # ---- projects --------------------------------------------------------
    def dir(self, pid, *parts):
        path = os.path.join(PROJECTS, pid, *parts)
        os.makedirs(os.path.dirname(path) if parts else path, exist_ok=True)
        return path

    def create(self, title, script):
        with lock:
            base = slugify(title)
            pid, i = base, 2
            while pid in self.projects or os.path.exists(os.path.join(PROJECTS, pid)):
                pid, i = f'{base}-{i}', i + 1
            p = {
                'id': pid, 'title': title, 'script': script, 'created': now(), 'stage': 1,
                'parse': {'bible': {'status': 'idle', 'chatId': None, 'error': None, 'tries': 0},
                          'scenes': []},
                'characters': [], 'locations': [], 'shots': [],
                'export': {'status': 'idle', 'progress': '', 'file': None, 'error': None,
                           'music': None, 'music_volume': 0.15},
                'log': [],
            }
            self.projects[pid] = p
            self.dir(pid)
            self.save(pid)
            return p

    def save(self, pid):
        with lock:
            p = self.projects[pid]
            path = os.path.join(PROJECTS, pid, 'project.json')
            tmp = path + '.tmp'
            with open(tmp, 'w', encoding='utf-8') as f:
                json.dump(p, f, indent=1, ensure_ascii=False)
            os.replace(tmp, path)

    def get(self, pid):
        return self.projects.get(pid)

    def delete(self, pid):
        with lock:
            self.projects.pop(pid, None)
            shutil.rmtree(os.path.join(PROJECTS, pid), ignore_errors=True)

    def log(self, pid, message):
        with lock:
            p = self.projects.get(pid)
            if not p:
                return
            p['log'].append(f'[{now()}] {message}')
            p['log'] = p['log'][-300:]
            self.save(pid)

    # ---- lookups ---------------------------------------------------------
    @staticmethod
    def find(items, item_id):
        for it in items:
            if it.get('id') == item_id:
                return it
        return None

    def slot(self, p, kind, item_id):
        """kind: char | loc | keyframe | video"""
        if kind == 'char':
            it = self.find(p['characters'], item_id)
            return it and it.setdefault('ref', new_slot())
        if kind == 'loc':
            it = self.find(p['locations'], item_id)
            return it and it.setdefault('ref', new_slot())
        it = self.find(p['shots'], item_id)
        return it and it.setdefault(kind, new_slot())
