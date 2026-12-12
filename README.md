# 🎬 Muse Film Studio

Tool dựng **phim thoại dài bằng AI** với **Muse của Meta**, gọi qua **API Muse của useapi.net**. Toàn bộ tool là **một file `MuseFilmStudio.exe`** đã nhúng sẵn ffmpeg, nên không cần cài Python hay ffmpeg: bấm đúp là chạy.

Bạn chỉ cần nhập **tiêu đề và kịch bản**. Tool sẽ làm qua 5 bước:

1. **Phân tích kịch bản**: lập danh sách **nhân vật** (ngoại hình, giọng nói, trang phục theo từng ngày) và **bối cảnh**.
2. **Duyệt ảnh tham chiếu**: tạo ảnh cho từng nhân vật và bối cảnh. Bạn có thể tạo lại, sửa prompt, hoặc tải ảnh của mình lên rồi bấm duyệt.
3. **Shot list**: chia mỗi cảnh thành các clip khoảng 10 giây. Bạn sửa được góc máy, hành động, thoại, nhân vật và trang phục; thêm, xóa hoặc đổi thứ tự shot.
4. **Sản xuất**: với mỗi shot, tool tạo một khung hình đầu từ ảnh tham chiếu (để giữ đúng mặt nhân vật và bối cảnh), rồi biến khung hình đó thành video 10 giây có thoại. Bạn làm lại cảnh chưa ưng, chọn bản ưng nhất và cắt bớt đầu hoặc cuối clip.
5. **Ghép phim**: nối các clip thành một file MP4, có thể thêm nhạc nền.

> useapi.net là dịch vụ của bên thứ ba, không liên quan tới Meta. Dịch vụ này điều khiển chính tài khoản Muse của bạn, nên có thể ngừng hoạt động nếu Meta thay đổi hệ thống.

---

## Tải về và chạy (Windows 10/11, 64-bit)

1. Vào mục **[Releases](../../releases)** của repo này và tải **`MuseFilmStudio.exe`**, khoảng 60 MB.
   - Nếu mục Releases chưa có bản nào: vào tab **Actions**, mở lần build mới nhất có dấu ✅, rồi tải gói ở phần **Artifacts** (cần đăng nhập GitHub).
2. Tạo một thư mục riêng, ví dụ `D:\MuseFilmStudio\`, và đặt file `.exe` vào đó. Dữ liệu dự án sẽ được lưu trong thư mục `data` ngay cạnh file này.
3. **Bấm đúp `MuseFilmStudio.exe`**. Một cửa sổ đen hiện lên và trình duyệt tự mở `http://127.0.0.1:8765`.
   - Windows có thể hiện cảnh báo **"Windows protected your PC"** vì file chưa được ký số. Bấm **More info**, rồi **Run anyway**.
   - Muốn tắt tool thì đóng cửa sổ đen. Tiến độ luôn được lưu lại: mở lại là tool chạy tiếp, kể cả những job đang tạo dở. Job nào đã gửi rồi sẽ **không bị gửi lại**, nên không tốn lượt hai lần.
4. Bấm **⚙ Cài đặt** và nhập:
   - **Token API useapi.net**: đăng ký useapi.net (15 USD/tháng) rồi lấy token theo hướng dẫn: https://useapi.net/docs/start-here/setup-useapi
   - **Email tài khoản Muse** đã thêm vào useapi.net theo hướng dẫn: https://useapi.net/docs/start-here/setup-muse. Theo useapi.net, tài khoản Muse phải được **tạo ở Mỹ hoặc Canada**; sau khi tạo xong thì gọi API từ đâu cũng được.
   - **Khung hình**: 16:9 cho YouTube, 9:16 cho Shorts.
   - **Phong cách hình ảnh chung**: đoạn mô tả này được thêm vào mọi prompt.

**Cập nhật bản mới:** tải `MuseFilmStudio.exe` mới rồi chép đè lên file cũ. **Giữ nguyên thư mục `data`.**

## Định dạng kịch bản

Mỗi cảnh bắt đầu bằng một dòng có chữ `SCENE`, `CẢNH`, `INT.` hoặc `EXT.`:

```
SCENE 1 — TRAIN PLATFORM — NIGHT
Emma sits alone on a bench, snow falling.
EMMA: I think I just missed the last train.
JOE: Last one left ten minutes ago, I'm afraid.

SCENE 2 — JOE'S KITCHEN — NIGHT
...
```

Nếu nhắm thị trường Mỹ/châu Âu thì nên viết thoại bằng tiếng Anh. Câu ngắn (dưới 12 từ) thì khẩu hình khớp hơn. Có sẵn kịch bản mẫu trong `tests/sample_script.txt`.

## Hạn mức và chi phí

- Gói Muse miễn phí (theo thử nghiệm của useapi.net): mỗi video tốn khoảng **2–3% hạn mức tuần**, mỗi ảnh khoảng **0–1%**. Như vậy một tuần làm được khoảng 30–50 video. Gói trả phí (Power, Maximum) có hạn mức lớn hơn.
- Một phim 10 phút cần khoảng 60 shot. Nếu tính cả lượt làm lại, con số thường gấp 1,5–2 lần.
- Khi hết hạn mức, tool **tự tạm dừng**, hiện giờ hạn mức được làm mới, rồi **tự chạy tiếp** sau giờ đó. Bạn cũng có thể bấm "Thử chạy tiếp ngay".

## Mẹo để nhân vật đồng nhất

- Ở bước 2, sửa phần **ngoại hình** cho thật cụ thể (màu mắt, kiểu tóc, nốt ruồi...). Chỉ duyệt khi ảnh đúng ý, vì mọi shot sau đều dựa vào ảnh này.
- Nếu có ảnh nhân vật làm sẵn ở công cụ khác, dùng nút **"Tải ảnh của tôi"**. Tải ảnh lên không tốn hạn mức.
- Nên giữ bật tùy chọn **"Tạo khung hình đầu trước khi làm video"** trong Cài đặt.
- Nếu một shot bị sai mặt, hãy **làm lại khung hình** trước khi làm lại video, vì khung hình rẻ hơn video nhiều.
- **Giọng nói:** Muse tạo giọng mới cho từng clip. Mô tả giọng của nhân vật đã được đưa vào mọi prompt, nhưng giọng vẫn có thể lệch đôi chút giữa các clip.

## Khi gặp lỗi

| Thông báo | Ý nghĩa |
|---|---|
| Muse từ chối | Muse không làm nội dung này. Sửa prompt hoặc hành động trong shot rồi làm lại. |
| Chờ hạn mức | Đã hết lượt trong tuần. Tool tự chạy tiếp khi hạn mức được làm mới. |
| Tài khoản cần đăng nhập lại | Meta yêu cầu kiểm tra bảo mật. Đăng nhập lại muse.ai rồi thêm lại tài khoản trên useapi.net. |
| 504 – có thể vẫn đã tạo file | Kiểm tra thư viện trên muse.ai trước khi bấm Làm lại. |
| Prompt nhắc tới image_N… | Prompt bạn tự viết nhắc tới ảnh không có trong shot. Chỉ dùng các image_N được liệt kê. |
| Tool đang chạy sẵn | Đã có một cửa sổ tool đang mở. Dùng tab trình duyệt hiện có. |

Nút **Nhật ký** ở góc phải ghi lại mọi sự kiện của dự án.

## File nằm ở đâu

```
MuseFilmStudio.exe
data/
  settings.json            token và cài đặt (đừng chia sẻ file này)
  bin/ffmpeg.exe           tự giải nén lần đầu ghép phim
  projects/<tên-dự-án>/
    project.json           toàn bộ dữ liệu dự án
    refs/                  ảnh tham chiếu
    keyframes/             khung hình đầu
    clips/                 video từng shot (giữ mọi bản đã làm)
    export/final.mp4       phim hoàn chỉnh
```

---

## Dành cho người phát triển

Tool viết bằng **Rust**: máy chủ web axum chạy ở 127.0.0.1, giao diện là một file HTML nhúng vào file chạy.

```
src/
  main.rs       Máy chủ web và các API cho giao diện
  worker.rs     Hàng đợi chạy nền: chat đọc kịch bản, tạo ảnh/video, tự thử lại, dừng khi hết hạn mức
  muse.rs       Kết nối API Muse của useapi.net (upload, job, chat, tải file, hạn mức)
  prompts.rs    Mọi prompt gửi cho Muse: tách nhân vật, chia shot, ảnh tham chiếu, khung hình, video
  assemble.rs   Ghép clip, cắt đầu/cuối, trộn nhạc nền
  ffmpeg.rs     ffmpeg nhúng sẵn (nén gzip), tự chọn bộ mã hóa H.264 (OpenH264 → Media Foundation → GPU)
  store.rs      Lưu dự án và cài đặt
ui/index.html   Giao diện 5 bước
build.rs        Nhúng ffmpeg khi biến môi trường MUSE_FFMPEG trỏ tới file ffmpeg
tests/          API giả lập (Python) và kịch bản mẫu
.github/workflows/release.yml   Tự build MuseFilmStudio.exe trên Windows
```

**Build:**

```
cargo build --release                                  # không nhúng ffmpeg (tìm ffmpeg cạnh file chạy hoặc trong PATH)
MUSE_FFMPEG=/đường/dẫn/ffmpeg.exe cargo build --release  # nhúng ffmpeg vào file chạy
```

**Phát hành bản mới:** tăng `version` trong `Cargo.toml` (ví dụ `1.0.1`) rồi push lên nhánh `main`. GitHub Actions sẽ build `MuseFilmStudio.exe` trên Windows và đăng lên mục Releases với tên `v1.0.1`. Push mà giữ nguyên version thì file của bản Release đó sẽ được thay bằng bản build mới.

**Chạy thử không tốn lượt** bằng API giả lập:

```
python -m uvicorn tests.mock_useapi:app --port 9911
MUSE_API_BASE=http://127.0.0.1:9911/v1/muse STUDIO_POLL=1 cargo run
```

Biến môi trường khác: `STUDIO_DATA` (thư mục dữ liệu), `STUDIO_PORT` (mặc định 8765), `STUDIO_NO_BROWSER=1` (không tự mở trình duyệt).

Thông tin bản quyền của ffmpeg và các thư viện: xem `THIRD_PARTY_NOTICES.md`.
