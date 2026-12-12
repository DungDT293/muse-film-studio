"""Join the chosen take of every shot into one MP4 with ffmpeg, with optional background music."""
import hashlib
import os
import re
import shutil
import subprocess
import threading

from .store import lock


def ffmpeg_exe():
    try:
        import imageio_ffmpeg
        return imageio_ffmpeg.get_ffmpeg_exe()
    except Exception:
        exe = shutil.which('ffmpeg')
        if not exe:
            raise RuntimeError('Không tìm thấy ffmpeg. Chạy lại start.bat để cài imageio-ffmpeg.')
        return exe


def _run(args):
    flags = 0x08000000 if os.name == 'nt' else 0  # CREATE_NO_WINDOW
    r = subprocess.run(args, capture_output=True, text=True, encoding='utf-8', errors='replace', creationflags=flags)
    if r.returncode != 0:
        raise RuntimeError('ffmpeg lỗi: ' + r.stderr[-800:])
    return r


def _probe(ff, path):
    r = subprocess.run([ff, '-hide_banner', '-i', path], capture_output=True, text=True, encoding='utf-8',
                       errors='replace', creationflags=0x08000000 if os.name == 'nt' else 0)
    err = r.stderr
    m = re.search(r'Duration: (\d+):(\d+):([\d.]+)', err)
    dur = int(m.group(1)) * 3600 + int(m.group(2)) * 60 + float(m.group(3)) if m else 0.0
    return dur, ('Audio:' in err)


def _size(aspect):
    return (1280, 720) if aspect == '16:9' else (720, 1280)


def export(store, pid, aspect):
    def progress(msg, status='running', **extra):
        with lock:
            e = store.get(pid)['export']
            e['status'], e['progress'] = status, msg
            e.update(extra)
            store.save(pid)

    try:
        ff = ffmpeg_exe()
        with lock:
            p = store.get(pid)
            items = []
            for s in p['shots']:
                if s.get('skip'):
                    continue
                v = s['video']
                if v.get('selected') is None:
                    continue
                take = v['takes'][v['selected']]
                if take.get('file'):
                    items.append((s['id'], take['file'], float(s.get('trim_start') or 0), float(s.get('trim_end') or 0)))
            music = p['export'].get('music')
            vol = float(p['export'].get('music_volume') or 0.15)
        if not items:
            raise RuntimeError('Chưa có clip nào để ghép.')
        W, H = _size(aspect)
        norm_dir = os.path.dirname(store.dir(pid, 'export', 'norm', 'placeholder'))
        parts = []
        for i, (sid, rel, t0, t1) in enumerate(items):
            progress(f'Chuẩn hóa clip {i + 1}/{len(items)} ({sid})')
            src = store.dir(pid, rel)
            key = hashlib.md5(f'{rel}|{t0}|{t1}|{W}x{H}|{os.path.getsize(src)}'.encode()).hexdigest()[:12]
            out = os.path.join(norm_dir, f'{i:04d}-{sid}-{key}.mp4')
            if not os.path.exists(out):
                dur, has_audio = _probe(ff, src)
                end = (dur - t1) if t1 > 0 and dur else None
                args = [ff, '-y', '-hide_banner', '-loglevel', 'error', '-i', src]
                if not has_audio:
                    args += ['-f', 'lavfi', '-i', 'anullsrc=r=48000:cl=stereo']
                if t0 > 0:
                    args += ['-ss', f'{t0:.2f}']
                if end:
                    args += ['-to', f'{end:.2f}']
                vf = (f'scale={W}:{H}:force_original_aspect_ratio=decrease,pad={W}:{H}:(ow-iw)/2:(oh-ih)/2,'
                      f'setsar=1,fps=30,format=yuv420p')
                args += ['-map', '0:v:0', '-map', '0:a:0' if has_audio else '1:a:0', '-vf', vf,
                         '-c:v', 'libx264', '-preset', 'veryfast', '-crf', '20',
                         '-c:a', 'aac', '-b:a', '160k', '-ar', '48000', '-ac', '2', '-shortest', out + '.tmp.mp4']
                _run(args)
                os.replace(out + '.tmp.mp4', out)
            parts.append(out)

        progress('Nối các clip')
        lst = store.dir(pid, 'export', 'list.txt')
        with open(lst, 'w', encoding='utf-8') as f:
            for path in parts:
                f.write("file '" + path.replace('\\', '/').replace("'", "'\\''") + "'\n")
        joined = store.dir(pid, 'export', 'joined.mp4')
        _run([ff, '-y', '-hide_banner', '-loglevel', 'error', '-f', 'concat', '-safe', '0', '-i', lst,
              '-c', 'copy', '-movflags', '+faststart', joined])

        final_rel = 'export/final.mp4'
        final = store.dir(pid, final_rel)
        if music and os.path.exists(store.dir(pid, music)):
            progress('Trộn nhạc nền')
            _run([ff, '-y', '-hide_banner', '-loglevel', 'error', '-i', joined, '-stream_loop', '-1',
                  '-i', store.dir(pid, music), '-filter_complex',
                  f'[1:a]volume={vol:.2f}[m];[0:a][m]amix=inputs=2:duration=first:dropout_transition=0:normalize=0[a]',
                  '-map', '0:v', '-map', '[a]', '-c:v', 'copy', '-c:a', 'aac', '-b:a', '192k',
                  '-movflags', '+faststart', final])
        else:
            shutil.copyfile(joined, final)
        dur, _ = _probe(ff, final)
        progress(f'Xong: {len(parts)} clip, {int(dur // 60)} phút {int(dur % 60)} giây', status='done',
                 file=final_rel, error=None)
        store.log(pid, f'Đã ghép phim: {len(parts)} clip.')
    except Exception as e:
        progress('', status='error', error=str(e))
        store.log(pid, f'Ghép phim lỗi: {e}')


def start_export(store, pid, aspect):
    with lock:
        e = store.get(pid)['export']
        if e.get('status') == 'running':
            return False
        e['status'], e['progress'], e['error'] = 'running', 'Bắt đầu', None
        store.save(pid)
    threading.Thread(target=export, args=(store, pid, aspect), daemon=True).start()
    return True
