# Muse Film Studio

Tool chạy trên máy bạn để dựng phim thoại dài bằng **Muse của Meta**, thông qua **API Muse của useapi.net**. Bạn chỉ cần nhập tiêu đề và kịch bản. Tool sẽ:

1. Đọc kịch bản để lập danh sách **nhân vật** (ngoại hình, giọng nói, trang phục theo từng ngày) và **bối cảnh**.
2. Tạo **ảnh tham chiếu** cho từng nhân vật và bối cảnh để bạn duyệt. Bạn có thể tạo lại, sửa prompt, hoặc tải ảnh của mình lên.
3. Chia từng cảnh thành **shot list** gồm các clip khoảng 10 giây. Bạn sửa được góc máy, hành động, thoại, nhân vật, trang phục, và thêm, xóa hay đổi thứ tự shot.
4. **Sản xuất**: với mỗi shot, tool tạo một khung hình đầu từ ảnh tham chiếu (để giữ đúng mặt nhân vật và bối cảnh), rồi biến khung hình đó thành video 10 giây có thoại. Bạn xem lại, làm lại cảnh chưa ưng, chọn bản ưng nhất và cắt bớt đầu hoặc cuối clip.
5. **Ghép** các clip thành một file MP4, có thể thêm nhạc nền.

> useapi.net là dịch vụ của bên thứ ba, không liên quan tới Meta. Dịch vụ này điều khiển chính tài khoản Muse của bạn, nên có thể ngừng hoạt động nếu Meta thay đổi hệ thống.

---

## Cài đặt (Windows)

1. Cài **Python 3.10 trở lên** từ https://www.python.org/downloads/. Khi cài, nhớ tick ô **"Add python.exe to PATH"**.
2. Đăng ký **useapi.net** (15 USD/tháng) và lấy API token theo hướng dẫn: https://useapi.net/docs/start-here/setup-useapi
3. Thêm tài khoản Muse vào useapi.net theo hướng dẫn: https://useapi.net/docs/start-here/setup-muse
   - Theo useapi.net, tài khoản Muse phải được **tạo ở Mỹ hoặc Canada**. Sau khi đã tạo thì gọi API từ đâu cũng được.
4. Tải code về máy theo một trong hai cách:
   - **Không cần Git:** trên trang repo, bấm nút xanh **Code**, chọn **Download ZIP**, rồi giải nén.
   - **Có Git:**
     ```
     git clone https://github.com/<tài-khoản-của-bạn>/muse-film-studio.git
     ```
5. Mở thư mục vừa tải, **bấm đúp `start.bat`**.
   - Lần đầu, tool cài thư viện mất khoảng 1–2 phút, sau đó tự mở trình duyệt tại http://127.0.0.1:8765
   - macOS/Linux: chạy `./start.sh`.

Cập nhật bản mới: nếu dùng Git thì chạy `git pull`; nếu tải ZIP thì tải lại và chép đè, **nhưng giữ nguyên thư mục `data/`** vì đó là nơi chứa dự án và token của bạn.
5. Bấm **⚙ Cài đặt** để nhập token, email tài khoản Muse, khung hình (16:9 cho YouTube, 9:16 cho Shorts) và phong cách hình ảnh chung.

Tắt tool bằng cách đóng cửa sổ đen. Tiến độ luôn được lưu lại: mở lại `start.bat` là tool chạy tiếp, kể cả những job đang tạo dở. Job nào đã gửi rồi sẽ **không bị gửi lại**, nên không tốn lượt hai lần.

## Định dạng kịch bản

Mỗi cảnh bắt đầu bằng một dòng có chữ `SCENE`, `CẢNH`, `INT.` hoặc `EXT.` để tool tách cảnh, ví dụ:

```
SCENE 1 — TRAIN PLATFORM — NIGHT
Emma sits alone on a bench, snow falling.
EMMA: I think I just missed the last train.
JOE: Last one left ten minutes ago, I'm afraid.

SCENE 2 — JOE'S KITCHEN — NIGHT
...
```

Nên viết thoại bằng tiếng Anh nếu nhắm thị trường Mỹ/châu Âu. Câu ngắn (dưới 12 từ) thì khẩu hình khớp hơn.

## Hạn mức và chi phí

- Gói Muse miễn phí (theo thử nghiệm của useapi.net): mỗi video tốn khoảng **2–3% hạn mức tuần**, mỗi ảnh khoảng **0–1%**. Như vậy một tuần làm được khoảng 30–50 video. Gói trả phí (Power 20 USD, Maximum 100 USD/tháng) có hạn mức lớn hơn.
- Một phim 10 phút cần khoảng 60 shot. Nếu tính cả lượt làm lại, con số thường gấp 1,5–2 lần.
- Khi hết hạn mức, tool **tự tạm dừng**, hiện thông báo kèm giờ hạn mức được làm mới, rồi **tự chạy tiếp** sau giờ đó. Bạn cũng có thể bấm "Thử chạy tiếp ngay".
- Thanh trên cùng luôn hiển thị % hạn mức đã dùng.

## Mẹo để nhân vật đồng nhất

- Ở bước 2, sửa phần **ngoại hình** cho thật cụ thể (màu mắt, kiểu tóc, nốt ruồi...). Chỉ duyệt khi ảnh tham chiếu đúng ý, vì mọi shot sau đều dựa vào ảnh này.
- Nếu có ảnh nhân vật làm sẵn ở công cụ khác, dùng nút **"Tải ảnh của tôi"**. Tải ảnh lên không tốn hạn mức.
- Nên giữ bật tùy chọn **"Tạo khung hình đầu trước khi làm video"** trong Cài đặt. Cách này tốn thêm khoảng 0–1% cho mỗi shot nhưng giữ mặt nhân vật tốt hơn hẳn.
- Nếu một shot bị sai mặt, hãy **làm lại khung hình** trước khi làm lại video, vì khung hình rẻ hơn video nhiều.
- **Giọng nói:** Muse tạo giọng mới cho từng clip. Tool đã đưa mô tả giọng của nhân vật vào mọi prompt, nhưng giọng vẫn có thể lệch đôi chút giữa các clip. Hãy sửa ô "Giọng nói" cho thật cụ thể (cao độ, giọng vùng miền, tốc độ).

## Khi gặp lỗi

| Thông báo | Ý nghĩa |
|---|---|
| Muse từ chối | Muse không làm nội dung này. Sửa prompt hoặc hành động trong shot rồi làm lại. |
| Chờ hạn mức | Đã hết lượt trong tuần. Tool tự chạy tiếp khi hạn mức được làm mới. |
| Tài khoản cần đăng nhập lại | Meta yêu cầu kiểm tra bảo mật. Đăng nhập lại muse.ai rồi thêm lại tài khoản trên useapi.net. |
| 504 – có thể vẫn đã tạo file | Kiểm tra thư viện trên muse.ai trước khi bấm Làm lại. |
| Prompt nhắc tới image_N… | Prompt bạn tự viết nhắc tới ảnh không có trong shot. Chỉ dùng các image_N được liệt kê. |

Nút **Nhật ký** (góc phải) ghi lại mọi sự kiện của dự án.

## File nằm ở đâu

`data/projects/<tên-dự-án>/`:
- `project.json`: toàn bộ dữ liệu dự án
- `refs/`: ảnh tham chiếu
- `keyframes/`: khung hình đầu
- `clips/`: video từng shot (giữ mọi bản đã làm)
- `export/final.mp4`: phim hoàn chỉnh

Token useapi.net được lưu trong `data/settings.json` trên máy bạn. Đừng chia sẻ file này cho ai.

## Cấu trúc code

```
app/
  main.py       Máy chủ web (FastAPI) và các API cho giao diện
  worker.py     Hàng đợi chạy nền: chat đọc kịch bản, tạo ảnh/video, tự thử lại, dừng khi hết hạn mức
  muse.py       Kết nối API Muse của useapi.net (upload, job, chat, tải file, hạn mức)
  prompts.py    Mọi prompt gửi cho Muse: tách nhân vật, chia shot, ảnh tham chiếu, khung hình, video
  assemble.py   Ghép clip bằng ffmpeg, cắt đầu/cuối, trộn nhạc nền
  store.py      Lưu dự án và cài đặt vào thư mục data/
  static/index.html   Giao diện 5 bước
tests/
  mock_useapi.py      API giả lập để chạy thử không tốn lượt
  sample_script.txt   Kịch bản mẫu 2 cảnh
start.bat / start.sh  Chạy tool
```

## Chạy thử không tốn lượt (cho người biết lập trình)

`tests/mock_useapi.py` là bản giả lập API useapi để thử toàn bộ quy trình:

```
python -m uvicorn tests.mock_useapi:app --port 9911
set MUSE_API_BASE=http://127.0.0.1:9911/v1/muse
set STUDIO_POLL=1
python -m uvicorn app.main:app --port 8765
```

Các prompt gửi cho Muse đều nằm trong `app/prompts.py`, nếu muốn chỉnh giọng văn của prompt thì sửa ở đó.
