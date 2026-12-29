# OxideMerge 開發指南

[English](development.md) | 繁體中文

本指南適用於建置、測試或發布 OxideMerge 的開發人員。若要安裝及使用程式，
請參閱[讀我檔案](../README_zh-TW.md)與[使用者指南](user-guide.zh-TW.adoc)。

## 目錄

- [從原始碼建置](#從原始碼建置)
- [建置指令](#建置指令)
- [結果的命名方式](#結果的命名方式)
- [測試](#測試)
- [持續整合](#持續整合)
- [文件維護](#文件維護)
- [版本發布](#版本發布)

## 從原始碼建置

請先透過 [rustup](https://rustup.rs/) 安裝 Rust 工具鏈。Linux 另需要 C 與 C++ 編譯器（`gcc` 與
`g++`，Fedora 系列為 `gcc-c++`）：讀取 RAR 壓縮檔的 UnRAR 程式庫以 C++ 撰寫。 X11、Wayland、鍵盤與
OpenGL 函式庫會在程式啟動時才載入，因此建置時不需要安裝這些函式庫的開發套件。

SFTP 功能會從原始碼建置 OpenSSL，因此需要 Perl：

- **Windows：** 安裝 [Strawberry Perl](https://strawberryperl.com/)，例如執行
  `winget install StrawberryPerl.StrawberryPerl`，然後開啟新的終端機。若要使用不在 `PATH` 中的
  Perl，請將 `OPENSSL_SRC_PERL` 設為其 `perl.exe`。Git for Windows 附帶的 Perl 無法使用。
- **Linux：** `perl` 及其 `IPC::Cmd` 模組（Fedora 為 `perl-IPC-Cmd`）。
- **macOS：** 系統內建的 Perl 即可。

在儲存庫資料夾中執行：

```sh
cargo build --release --locked
cargo test --locked
```

macOS 與 Linux 的程式位於 `target/release/oxidemerge`，Windows 則為
`target/release/oxidemerge.exe`。執行 `make demo` 可開啟範例資料夾比較。

### 版本資訊

「關於」與 `--version` 會顯示目前執行的建置版本：

- 開發版本會顯示 Git 短版修訂編號。若已追蹤的檔案有尚未提交的變更，編號後會加上 `-dirty`。
- 從 `v版本號` 標籤乾淨建置的最佳化版本，會顯示以世界協調時間表示的建置日期。
  若要讓每次建置都得到相同的日期（可重現的建置），請設定 `SOURCE_DATE_EPOCH`。
- 沒有 Git 資訊時，若 `GITHUB_SHA` 有效就使用它，否則顯示 `unknown`。

## 建置指令

[Makefile](../Makefile) 為常用工作提供簡短的指令，需要 GNU Make。執行 `make help` 可列出所有目標。

### 建置與執行

| 指令 | 用途 |
| --- | --- |
| `make` 或 `make release` | 建置最佳化的程式到 `target/release/oxidemerge`。之後再建置會沿用上次的編譯，不必把整個程式重新最佳化。 |
| `make opt-size` | 建置最佳化檔案大小的程式，與 CI 打包的相同（`release-size` 設定檔：`opt-level = "s"`、fat LTO、單一 codegen unit），輸出到 `target/release-size/`。建置時間長得多。 |
| `make build` | 建置偵錯版本。 |
| `make run ARGS="a.txt b.txt"`、`make run-release ARGS="a.txt b.txt"` | 以指定的路徑執行偵錯版本或最佳化版本。 |
| `make demo`、`make demo-text`、`make demo-3way`、`make demo-3way-merge`、`make demo-3way-folder`、`make demo-conflict` | 開啟範例比較。 |
| `make demo-web`、`make demo-web-text`、`make demo-web-headings`、`make demo-web-tables` | 開啟網頁比較範例。後三者示範「格式化」模式。 |
| `make install`、`make uninstall` | 將程式安裝到 Cargo 的程式資料夾（預設為 `~/.cargo/bin`），或從中移除。 |
| `make shell-register`、`make shell-unregister` | 安裝程式並註冊檔案管理員整合，或移除檔案管理員中的項目。 |
| `make languages` | 列出可用的介面語言。 |
| `make clean` | 移除建置結果與本機產生的套件。 |

[samples/README.md](../samples/README.md) 列出每個範例及其示範的功能。網頁比較範例請參閱
[samples/web/README.md](../samples/web/README.md)。

### 檢查程式碼

| 指令 | 用途 |
| --- | --- |
| `make fmt-check` | 檢查 Rust 程式碼格式；`make fmt` 會自動修正格式。 |
| `make check` | 依目前的建置設定，對所有目標執行型別檢查。 |
| `make lint` | 執行 Clippy，並將警告視為錯誤。 |
| `make test` | 執行單元測試、介面測試與命令列測試。 |
| `make docs-check` | 只執行讀取文件的測試：結構、本機連結、錨點與圖片、版本、JSON 範例、選項。請參閱[文件檢查](#文件檢查)。 |
| `make docs-html` | 將兩份使用者指南轉譯為 HTML 頁面以供檢視；Asciidoctor 發出任何警告即失敗。 |
| `make docs-links` | 連線檢查文件中指向其他網站的連結。請在發行前手動執行。 |
| `make deny` | 執行與 CI 相同的相依套件檢查：授權、禁用、來源與安全公告（`cargo deny check`）。它會先更新 Cargo 保存的 crates.io 索引，因為 cargo-deny 從那裡找出已撤回的版本，卻從不更新它。 |
| `make release-check` | 執行 CI 打包標籤前的檢查：標籤必須與 `Cargo.toml` 中的版本相符，`CHANGELOG.md` 有該版本的說明與發行日期，且文件已不再將該版本標示為尚未發行。 |
| `make ci` | 依序執行 `check`、`lint`、`test` 與 `deny`；`HEAD` 有 `Cargo.toml` 中該版本的標籤時，也會執行 `release-check`。 |
| `make gui-smoke` | 建置發行版本、開啟實際視窗，並檢查比較結果。 |
| `make docker-test` | 在 Docker 容器中執行 Linux 檢查，並使用實際的測試伺服器。請參閱 [Docker 測試環境](#docker-測試環境)。 |
| `make check-platforms` | 對 Makefile 列出的 Windows、macOS 與 Linux 目標執行型別檢查。請先以 `rustup target add` 安裝各目標的標準函式庫。 |

### 產生套件

| 指令 | 用途 |
| --- | --- |
| `make dist` | 以 `make opt-size` 建置，並在 `dist/` 產生套件：Windows 為 ZIP 檔，macOS 與 Linux 為 TAR.GZ 檔。 |
| `make appimage` | 依本機處理器架構（x86_64 或 aarch64）產生 Linux AppImage。Docker 可以使用時（Windows 與 macOS 一律如此，Linux 與 WSL 則在 `docker info` 成功時；若不成功，會顯示訊息並改在主機上建置），會如同 CI 在 glibc 2.28 的 AlmaLinux 8 容器中建置，因此 AppImage 可在 RHEL 8 上執行。`make appimage-native`（或 `APPIMAGE_DOCKER=0`）則直接在 Linux 主機上建置：需要 X11、Wayland 與鍵盤函式庫，且產生的 AppImage 需要與主機相同或更新的 glibc。兩者都會下載 `appimagetool`。 |
| `make user-guide` | 在 `dist/` 產生英文與繁體中文 PDF 指南。 |
| `make user-guide-pdf` | 在 `docs/dist/` 產生相同的指南，檔名為 `oxidemerge-user-guide.pdf` 與 `oxidemerge-user-guide.zh-TW.pdf`。這些檔案會提交到儲存庫，每次建置都會取代它們。 |

變更使用者指南或其圖片後，請執行 `make user-guide-pdf`，並將 PDF 檔案與變更一起提交，讓
`docs/dist/` 始終保有最新的指南。

在 Windows 與 macOS 上，這兩個目標都在 Docker 中執行：請啟動 Docker Desktop（在 Windows 上使用 Linux
容器模式），再用 GNU Make 執行任一目標。目標會建置可重複使用的映像檔，其中的 Asciidoctor 版本與 CI
相同，並將 PDF 寫回儲存庫。

在 Linux 上，這兩個目標會直接執行 `scripts/build-user-guide.sh`。在 Linux 或 macOS 上直接執行
此指令碼時，需要 Asciidoctor PDF、`curl`、`shasum`、含 `fontTools` 的 Python 3、fontconfig 與
DejaVu Sans 字型。指令碼會自動下載所需的 Noto Sans CJK 字型。使用 Docker 的目標會在容器內提供
這些相依套件。

### Windows 啟動器

Windows 的發行版本會開啟視窗，而 PowerShell 與 `cmd` 提示字元不會等待這類程式。`oxidemerge.com` 來自
`launcher/` 中的套件 `oxidemerge-launcher`，是它們會先找到（`PATHEXT` 中 `.COM` 排在 `.EXE` 之前）並會
等待的主控台程式。它以相同的參數啟動旁邊的 `oxidemerge.exe`，並以相同的結束代碼結束。

Cargo 無法將程式命名為 `.com`，因此在 Windows 上，`make release`、`make opt-size`、`make install` 與
`make dist` 會建置 `oxidemerge-launcher.exe`，再複製成該名稱；單獨執行 `cargo build` 則不會。偵錯版本本身
就有主控台，不需要啟動器。

- 參數由 `oxidemerge.exe` 解析，因此新增選項時不必修改啟動器。視窗開啟後，它會設定啟動器在
  `OXIDEMERGE_LAUNCHER` 中指定的事件（`src/console.rs`）；合併則不會，因為呼叫它的程式需要結束代碼。
- 之後，啟動器只在命令殼層原本就不會等待 `oxidemerge.exe` 時結束：由 PowerShell 啟動，或 `cmd` 的主控台標題
  結尾是這個命令，而不是批次檔的名稱。無法判斷時一律等待，因為批次檔或其他程式接著可能會讀取或刪除檔案。
- 視窗開啟後，`oxidemerge.exe` 會離開主控台，因此在提示字元按 `Ctrl+C` 或關閉終端機時，不會一併結束它。

`cargo test -p oxidemerge-launcher` 會執行測試，其中大多只在 Windows 上執行。在 `make release` 之後，
下列命令會從 PowerShell 與 `cmd` 執行 OxideMerge；CI 會對 Windows 套件執行這兩者：

```powershell
powershell -ExecutionPolicy Bypass -File scripts/launcher-smoke.ps1 target/release
```

## 結果的命名方式

凡是可能不是單純成功的功能，都要回報它屬於七種結果中的哪一種。`core::problem::Problem`
就是這套分類，請勿另行建立平行的分類：

| 結果 | 含意 | 來源範例 |
| --- | --- | --- |
| `ambiguous` | 輸入還有同樣可能的另一種解讀；結果仍成立，但需要人工確認 | 無法區分的重複項目：語意與樹狀檢視會自行標示這類列 |
| `stale` | 輸入已不是產生結果或計畫時的樣子 | 同步預覽後檔案有變更 |
| `unsupported` | 輸入或要求屬於此功能拒絕處理的類型 | 不支援的格式、版本或檔案類型；缺少或重複的索引鍵欄位；筆數超過上限的表格 |
| `read_failure` | 讀取失敗或必然失敗 | 沒有權限；其他程式開著該檔案且不允許共用 |
| `write_failure` | 寫入失敗或必然失敗 | 沒有權限；磁碟空間不足 |
| `canceled` | 使用者中止 | 「停止」或「取消」 |
| `recovery_needed` | 變更中途停止且無法完全復原，並保留了復原日誌 | 無法完全還原的回復 |

功能若有自己的結果類型，應對應到上述分類，而非取而代之：I/O 錯誤使用 `Problem::of_io`
（結果依讀取或寫入而不同），無法依要求使用的索引鍵或表格則使用 `Problem::of_table`。需要新的對應時，
請在這些函式旁新增對應函式，而不是新增列舉。

這些名稱會以兩種方式呈現給使用者。`--sync-apply` 與 `--sync-recover` 會在 JSON 中以 `problem`
輸出結果，使用上表中的序列化名稱，供指令稿判斷；這屬於相容性介面，變更列舉名稱時必須在發行說明中記載
。`Problem::label()` 提供已翻譯的簡短名稱（`lang/*.json` 中的 `problem.*`），
供會先標示問題類型再說明細節的檢視使用。細節仍沿用各功能自己的用語：分類說明的是發生了哪一類情況，
而不是發生了什麼事。

## 測試

`cargo test` 涵蓋三個部分：

- **核心功能：** 比較、合併、修補檔、資料夾與檔案操作。 `src/core/regress.rs`
  中的隨機測試也會產生差異、合併與修補案例進行驗證。
- **介面操作：** 在沒有顯示器的情況下操作實際的檢視畫面，涵蓋選單、編輯、拖放檔案與儲存結果。
  視窗測試失敗時，會將詳細資訊寫入 `target/gui-tests/<test>.txt`。
  畫面上若有欄位、清單或核取方塊沒有供螢幕閱讀器使用的名稱，任何視窗測試都會失敗：旁邊有標題時請用
  `labelled_by`，沒有標題時請用 `accessible_name`；欄位的內容、提示文字與工具提示都不算名稱。
  沒有標題的核取方塊請用 `widgets::bare_checkbox`，並傳入名稱。
- **命令列行為：** `tests/cli.rs` 中的測試會執行程式，檢查結束代碼、報告、修補檔與錯誤訊息。

測試使用獨立的設定資料夾，不會變更您的設定。其他不應影響設定的測試，也可以將 `OXIDEMERGE_CONFIG_DIR`
指向另一個資料夾。部分網頁測試會啟動本機 HTTP 伺服器，因此測試環境必須允許程式監聽本機網路連接埠。

版本控制的測試會使用實際的程式：Git、Subversion 的 `svn` 與 `svnadmin`，以及 Mercurial 的 `hg`。
找不到 Subversion 或 Mercurial 時，相關測試會印出已略過並視為通過，因此請先安裝它們再執行這些測試。
持續整合工作流程不會安裝 Subversion 或 Mercurial，只有執行環境本身已有時才會執行；
[Docker 測試環境](#docker-測試環境)則兩者都會安裝。Perforce 一律以模擬的 `p4` 測試。在 Linux 與 macOS 上，若已安裝 `p4` 與 `p4d`，還會有測試在暫存資料夾中執行真正的伺服器；
每次執行命令時，`p4` 會自行啟動該伺服器。

### 已保存的報告

以固定輸入產生的語意、版本摘要、影響與原則報告，必須與 `tests/fixtures/reports` 中的報告
相同，只有擷取時間可以不同。若您有意變更報告內容，請執行下列指令更新已保存的報告，
再檢查其中的變更：

```sh
OXIDEMERGE_UPDATE_REPORTS=1 cargo test --test cli reports_match
```

### 格式檢查

下列指令只執行格式檢查：

```sh
cargo test --release --locked format_regression -- --nocapture
```

這些檢查確認修補檔會保留位元組順序標記與換行字元、已忽略的文字變更維持忽略，以及在混用換行字元時，
合併、儲存與復原都能正確運作。它們也會確認結果與 Git 簽出及 Git 修補檔相容，因此必須安裝 Git。
持續整合會在 Windows、Linux 與 macOS 上，於完整測試中執行這些檢查。

### 翻譯檢查

若 `lang/` 中的語言檔缺少 `lang/en.json` 的鍵、含有英文沒有的鍵、同一個鍵出現兩次、少了或多了
`{placeholder}`、提到的按鍵與英文不同（`Ctrl+V`、`F5`；德文的 *Strg* 視為 *Ctrl*），或將刪除、
取代或遺失工作的警告留為英文，`i18n` 測試就會讓建置失敗。這些測試也會確認
`docs/user-guide.zh-TW.adoc`、`docs/development.zh-TW.md`、`docs/supported-formats.zh-TW.md` 與
`README_zh-TW.md` 的標題、層級與錨點都與英文文件相同，且使用者指南中的每個 `<<anchor>>` 都存在
（請參閱[文件檢查](#文件檢查)）。另有一個視窗測試會以每種語言，
在 800 × 600 的視窗中開啟復原提示與「選項」對話方塊，若有按鈕超出視窗或與其他按鈕重疊就會失敗。

```sh
cargo test --locked i18n::
```

這些測試無法判斷譯文是否自然，仍需由母語人士審閱。

### 文件檢查

`make docs-check` 只執行讀取文件的測試，與持續整合的 *Documents* 工作相同。測試建置完成後只需幾秒，
也不需要網路：

- 英文與繁體中文的成對文件維持相同的結構（見上文）；
- 讀我檔案、`CHANGELOG.md`、`SECURITY.md`、`samples/README.md`，以及 `docs/` 中每個 Markdown 與
  AsciiDoc 檔案（不含子資料夾）裡的本機連結、圖片與 `include::`，都指向確實存在、且大小寫完全相同的
  檔案；每個 `#fragment` 也都指向該檔案中的標題或錨點（Markdown 依 GitHub 產生標題片段的方式，
  AsciiDoc 則看明確定義的錨點）。指向 `{repo-url}/blob/main/…` 或
  `https://github.com/kuopinghsu/OxideMerge/blob/main/…` 的連結，會當作它所指的本機檔案檢查。
  每份 AsciiDoc 文件中的每個錨點只能定義一次；附有連結文字的網址，前面必須是空格或 ASCII 標點符號，
  若緊接在全形字元之後，頁面會直接顯示網址，而不是連結；
- 兩份使用者指南的 `:revnumber:` 都是 `Cargo.toml` 中的版本，且 `CHANGELOG.md` 有該版本的段落；
- 每個 JSON 範例都符合它所示範的格式：程式能無誤讀取的工作檔或比較規則檔、能匯入的佈景主題檔，或
  `--job` 與 `--merge-recover` 的輸出，且不含程式不會寫出的鍵。範例前註明是範例檔
  （緊接在前的 `` `samples/…` ``）時，內容必須與該檔案相同；`samples/` 中的工作檔與比較規則檔也會讀取；
- 文件中提到的每個 `--選項` 都是本程式的選項，或測試中列出的其他程式的選項（Git、Subversion、cargo 等）；
  `--help` 顯示的每個選項，兩份使用者指南都有說明。`CHANGELOG.md` 只讀取 `Cargo.toml` 中版本的段落，
  因為較舊的段落記載的是當時的選項名稱；
- 在使用者指南的選項表格中，每個選項的值名稱與 `--help` 相同（`--report <FILE>`），開關選項不帶值，
  有預設值的選項，其說明會寫出預設值；
- 支援的格式頁面列出的副檔名與程式實際使用的完全相同，包括哪些有「格式化」檢視、哪些是已簽章的套件；
  「可試用的範例」中的每一組檔案都會如頁面所述開啟；各影像格式的儲存方式，以及各種文件是否納入註解與
  註腳，也與頁面相符。讀我檔案、功能比較與指南中關於檔案類型的各章，不會提到其他副檔名；
- 兩份使用者指南以相同的順序顯示相同的圖片，各自取自該語言的資料夾；`docs/images/en/` 與
  `docs/images/zh-TW/` 中的每張圖片都有顯示，且都是 `scripts/doc-screenshots.sh` 會拍攝的圖片，或五張以手動
  拍攝的圖片之一（三張 P4V 圖片、`windows.png` 與 `linux.png`）；每張圖片都有標題、供螢幕閱讀器朗讀的文字（含半形逗號時須加上引號，否則 AsciiDoc 會把
  逗號之後當成寬度），並在 `docs/images/pictures.tsv` 中占一行；兩份讀我檔案顯示相同的圖片；
- 使用者指南中提到的每個 `samples/…` 路徑都存在，且「工作流程逐步說明」的各節在兩種語言中使用相同的
  範例。步驟中關於範例的描述（例如差異數量），由 `src/ui/guide_workflow_tests.rs` 與
  `src/core/folder_sync.rs` 中的測試檢查，並由 `cargo test` 執行：變更範例時，請一併修改步驟；
- `samples/` 中的每個範例，或它所在的資料夾，都在其中一份 README 中有說明；在命令列比較範例的結果，也與
  `samples/README.md` 所述相同；
- 文件中提到的每個選單路徑（例如「檢視 → 自動換行」），都與該語言的介面文字相同。其他程式的選單列在測試中；
- 兩份使用者指南的快速鍵表格列出程式的每個按鍵，且沒有多餘的按鍵；
- 使用者指南中供持續整合使用的指令碼，以 `/bin/sh` 和測試建置的程式執行時，會以 `0`、`1`（並寫出報告）
  與 `2` 結束；在 Windows 上，PowerShell 版的指令碼以 Windows PowerShell 5.1 執行時也是如此；
- 每日的持續整合執行，在只變更文件、只變更圖片、只變更功能比較、重新命名，以及同時變更程式碼時，
  都會選擇執行文件檢查（`scripts/classify-changes.sh`）；
- [功能佐證清冊](feature-evidence.md)的每一列都有已知的狀態、列出存在的原始檔與測試，並連結到說明它的
  位置；沒有測試的列標示為 *unverified*；功能比較的每一列在清冊中也都有佐證。標示 ᴺ 的列
  （尚未發行的版本新增）必須以尚未發行的功能為依據，其他列則必須以已發行的功能為依據；
- 兩份功能比較對相同的列給予相同的評等，版本與說明編號也相同；
- 讀我檔案中的工作範例可以當作工作執行。

```sh
make docs-check
```

指令碼與持續整合的測試只在 Linux 與 macOS 上執行。這些測試不會連線到其他網站，也無法判斷圖片是否仍與
目前的程式相符。失敗時會指出檔案、行號與問題所在：請修正文件，或修正連結所指向的標題或錨點。若要重新命名
有其他地方連結到的標題，請加上明確的錨點，而不要讓連結失效。文件示範其他程式的選項，或加入手動拍攝的
圖片時，請將它加入測試中對應的清單。

另有兩項檢查在發行前手動執行：

- `make docs-html` 會將兩份使用者指南連同圖片轉譯為 HTML 頁面，放在 `target/docs-html/docs/`；
  Asciidoctor 發出任何警告（例如表格損壞，或交互參照指向不存在的錨點）即失敗。請開啟頁面檢視較長的標題、
  較寬的表格與圖片，也請在較窄的視窗中檢視。需要 `asciidoctor`（`gem install asciidoctor`）。持續整合的
  *Documents* 工作會在文件變更時執行它。
- `make docs-links` 會連線到文件中指向的其他網站。只有網站表示頁面不存在（404 或 410）時才會失敗；
  逾時、受到流量限制或拒絕指令碼存取的網址會列為未檢查，請在瀏覽器中開啟確認。指向本儲存庫自身檔案的
  連結由 `make docs-check` 檢查，因為它們可能還沒有推送。

### 隨機測試

隨機測試失敗時會輸出一個種子值。可用此種子值重新執行相同案例，或執行更多案例：

```sh
OXIDEMERGE_TEST_SEED=<seed> cargo test regress
OXIDEMERGE_TEST_CASES=20000 cargo test --release regress
```

### 視窗測試

若要以實際的程式視窗進行測試，請執行 `make gui-smoke` 或 `scripts/gui-smoke.sh path/to/oxidemerge`。
指令碼會檢查開始頁、雙檔文字、三檔合併、資料夾、相同文字、表格（CSV）、二進位、XML 與影像比較
（以及 Linux／macOS 上的當機復原）。相同主要模式的無顯示覆蓋在
`primary_comparison_modes_open_with_a_clear_outcome`，並隨 `cargo test`／`make ci` 一併執行。
Linux 沒有顯示環境時，會自動啟動 Xvfb。設定 `OXIDEMERGE_SMOKE_REPORT=<file>` 後，程式會在比較完成時，
將分頁與訊息寫入該檔案，然後關閉。這些檢查、`--ui-test`（含 `make ui-baselines`）與
`make update-snapshots` 會傳入 `--geometry`，讓視窗每次都以相同大小與外框位置開啟。視窗每次出現在不同位置時，對齊像素格的方式不同，同一段文字的反鋸齒也會不同。`--geometry` 使用 X11 形式：`1280x800` 設定內框大小，`+100+100` 設定外框左上角（從螢幕左上算起），`1280x800+100+100` 則兩者都設定。`-geometry` 與 `-geometry=WIDTHxHEIGHT+X+Y` 是同一個選項。未加此參數時，一般啟動仍會還原上次的位置。加上之後，這次執行會採用該大小與位置（蓋過已儲存的位置），且不會寫入下次啟動。`--window-size` 可與只有位置的值（例如 `+100+100`）併用；兩者都指定大小時，程式會停止。指令稿使用 `1280x820+100+100`，UI 基準圖則維持 `1280x800+100+100`。

若要以固定主題、語系與視窗大小開啟具名的樣本情境（開發用測試框架），請使用 `--ui-test`。
未設定 `OXIDEMERGE_CONFIG_DIR` 時會隔離到暫存設定目錄，並把該情境的樣本複製到固定名稱的私有樹
（`oxidemerge-ui-fixtures/<scenario>/…`），加上固定的修改時間（不會寫入儲存庫的 `samples/`），
擷取時會清除滑鼠懸停，並可用 `--screenshot` 存圖（等同 `OXIDEMERGE_SCREENSHOT`）：

```bash
oxidemerge --ui-test --scenario text-compare --theme light \
  --lang zh-TW --geometry 1280x800+100+100 --screenshot /tmp/text.png
```

情境：`start`、`text-compare`、`three-way`、`folder`、`identical`、`table`、`binary`、`xml`、
`image`。若命令列另給路徑，會取代該情境的預設樣本，並略過上述私有複製（因此會使用你傳入的
路徑；若指向活的 `samples/`，則直接開啟那裡）。

要比對擷取結果與各平台基準圖（不開啟 GUI）：

```bash
oxidemerge --diff-screenshots actual.png tests/fixtures/ui-baselines/macos/text-compare.png
```

`make ui-baselines` 會跑過各情境（或 `ARGS="text-compare folder"`）並比對；  
`make ui-baselines UPDATE=1` 會寫入 `tests/fixtures/ui-baselines/<platform>/<scenario>.png`。
預設容差偏嚴（尺寸須相同；相異像素 ≤0.2%；平均 |Δ| ≤ 3）。詳見
`tests/fixtures/ui-baselines/README.md`。

在 Linux 與 macOS 上，指令碼也會以實際的程序檢查當機復原：先開啟復原功能啟動程式，
等第一份快照寫入後以 `kill -9` 結束程式，再確認下次啟動時會提供兩個檔案的復原，
且在使用者選擇之前保留快照。

若要製作文件圖片，設定 `OXIDEMERGE_SCREENSHOT=<file.png>` 後，程式會在比較完成時，
直接儲存它所繪製的視窗畫面（不需擷取螢幕），然後關閉。將 `OXIDEMERGE_SCREENSHOT_COMMAND`
設為命令的標籤鍵（例如 `cmd.sync_folders`），會先執行該命令；`cmd.view_tree`、`cmd.view_semantic`、
`cmd.view_table`、`cmd.view_formatted` 與 `cmd.view_text` 會將文字比較切換到對應的檢視。搭配
`OXIDEMERGE_CONFIG_DIR` 與設定 `language` 的 `config.json`，即可擷取其他語言的畫面；設定
`"theme": "Light"` 則不論系統外觀，都能擷取使用手冊所用的淺色畫面。下列手動範例直接開啟活的
`samples/` 路徑，適合臨時擷取一張圖；它們不會像 `make update-snapshots` 與 `--ui-test` 那樣
蓋上固定的修改時間。例如：

```bash
OXIDEMERGE_CONFIG_DIR=/tmp/shots OXIDEMERGE_SCREENSHOT=xml-tree.png \
  OXIDEMERGE_SCREENSHOT_COMMAND=cmd.view_tree \
  target/release/oxidemerge --geometry 1280x820+100+100 \
  samples/xml/catalog-left.xml samples/xml/catalog-right.xml
```

`OXIDEMERGE_SCREENSHOT_COMMAND` 也可以放入以 `;` 分隔的多個步驟，依序執行，每一步都等視窗在前一步後
穩定下來才開始：

- 命令的標籤鍵，同上；
- `click:<名稱>`：在無障礙樹中找到該名稱最上層、可點選的控制項並點一下。名稱可以是標籤鍵（例如
  `drawer.toggle` 或 `btn.edit`，依視窗的語言讀取），也可以是文字本身。沒有名稱完全相同的元件時，
  會點名稱以它開頭或包含它的元件，例如名為 `<cat:catalog>` 的樹狀列；
- `right-click:<名稱>`：與 `click:` 相同，但按滑鼠右鍵，用來開啟右鍵選單，例如在「變更統計」欄標題上
  `right-click:col.changes`；
- `select:<路徑>`：將比較資料夾中該相對路徑且符合目前篩選條件的檔案或資料夾設為目前項目；
- `type:<文字>`：在點選的欄位中輸入文字；
- `key:<名稱>`：按一下按鍵，名稱依 egui 的命名，例如 `Escape` 或 `Enter`；
- `hover:<名稱>`：將指標停在該名稱最上層的控制項或文字上，直到拍下畫面，讓它的工具提示出現在圖片中，
  或讓選單項目的子選單展開。名稱的寫法與 `click:` 相同，不可點選的文字（例如「變更統計」欄的數值）
  也算在內；之後的 `click:` 會移開指標。

某一步在約兩秒內無法完成時，程式會不儲存圖片就結束，並列出視窗中顯示的名稱。例如，資料夾比較的
審閱工作區，以及「變更統計」欄數值的工具提示：

```bash
OXIDEMERGE_SCREENSHOT=review.png \
  OXIDEMERGE_SCREENSHOT_COMMAND='select:src/main.rs;click:drawer.toggle' \
  target/release/oxidemerge --geometry 1280x820+100+100 samples/left samples/right

OXIDEMERGE_SCREENSHOT=changes-tooltip.png \
  OXIDEMERGE_SCREENSHOT_COMMAND='select:src/main.rs;hover:50%' \
  target/release/oxidemerge --geometry 1280x820+100+100 samples/left samples/right
```

在 macOS、Linux，或在 Windows（Git Bash，或 PowerShell／cmd；後者的 `bash` 通常是 WSL）上，
於已安裝 GNU Make 的環境從儲存庫根目錄執行 `make update-snapshots`，即可建置發行版並更新英文與
繁體中文使用手冊的畫面截圖。與 `--ui-test` 相同，腳本會把 `samples/` 複製到固定名稱的資料夾
（`/tmp/oxidemerge-doc`，Windows 上是 `Public` 資料夾中的 `oxidemerge-doc`，與 ui-test 的樹分開）並蓋上固定的
修改時間、清除懸停（`hover:` 步驟停住指標時除外），並傳入 `--geometry`，因此連續執行的畫面會一致（仍可能有一般的
作業系統字型／GPU 差異）。圖片中顯示的是該資料夾的路徑，不含使用者名稱，也不在家目錄中。設定 `GEOMETRY=none`
的圖片不傳入 `--geometry`：`p4 resolve` 的四個檔案必須單獨傳入，才會視為合併。英文截圖若已存在於頂層的
`images/`（README 用圖），也會一併更新到該處。若只要更新兩種語言的指定圖片，請執行
`make update-snapshots ARGS="start text"`。指令會先檢查指定的圖片名稱，等所有截圖都成功後才替換
手冊中的圖片。

兩種語言會同時拍攝，在 Mac 上拍完全部圖片約需一分鐘。拍攝時，程式會當作視窗正在接收鍵盤輸入，並忽略系統傳來的
按鍵，因此您可以繼續工作，但請不要遮住這些視窗：macOS 不會繪製被遮住的視窗。沒有完成的拍攝會再試一次。
視窗若顯示錯誤訊息，就不會存成圖片：程式會印出該訊息，並以 2 結束。PNG 檔案經過壓縮，不會損失任何像素。

`docs/images/pictures.tsv` 為每張圖片記錄一行：拍攝所用的程式與系統、日期，以及比較的檔案（步驟在腳本中）。
重新拍攝後內容相同的圖片會保留原來那一行。手動拍攝的圖片，其各行請自行更新。含有未提交變更的建置會記錄為 `-dirty`，
因此若需要確切的原始碼，請以發行版的提交建置後再拍攝。

在沒有顯示器的 Linux 上，腳本會啟動 Xvfb（請安裝 `xvfb` 或
`xorg-x11-server-Xvfb`），並使用 Mesa 軟體繪製。若 Windows 未安裝 GNU Make，請先執行
`cargo build --release`，再執行 `bash scripts/doc-screenshots.sh target/release/oxidemerge.exe`。
從 WSL 執行時跑的是 Windows 版程式：腳本會透過 `WSLENV` 傳入 `OXIDEMERGE_SCREENSHOT` 與其餘截圖
設定，並使用 Windows 路徑，視窗才會拍照並關閉。若單次擷取超過約兩分鐘仍未結束，Windows 會以
`taskkill` 結束行程（Git Bash 無法對原生 `.exe` 送出 `SIGKILL`，WSL 的行程編號也不是 Win32 pid），
其他平台則用 `kill -KILL`；若視窗關閉被忽略，程式也會依牆上時間期限自行結束。三張 P4V 圖片需在
Perforce 中手動擷取。`windows.png` 需在 Windows 上、`linux.png` 需在使用 GNOME 與 Wayland 的 Ubuntu 上，
以兩種語言手動擷取，因為腳本拍攝的圖片不含標題列：
請使用 `--geometry 1280x820+100+60`、淺色主題，並比較 `samples/left/src/main.rs` 與
`samples/right/src/main.rs`，再將圖片縮放為 1600 像素寬。

發行前，也請在最窄的視窗（640 × 400）與 1.5 倍字型下，以德文或其他用字較長的語言檢視主要的檢視與對話框：
按鈕不可被截斷，文字也不可互相遮蓋。可在 `OXIDEMERGE_CONFIG_DIR` 的 `config.json` 中設定 `ui_font` 與
`code_font`，並在直接擷取時傳入 `--geometry 640x400+100+100`。

OxideMerge 會將使用手冊的截圖儲存為 1600 像素寬，並維持原始長寬比。直接使用
`OXIDEMERGE_SCREENSHOT` 擷取時，預設採用視窗實際繪製的大小，也可用
`OXIDEMERGE_SCREENSHOT_WIDTH` 指定圖片寬度。

在 macOS 上，視窗按鈕（關閉、縮到最小、放大）是系統畫的，不是程式畫的，所以儲存圖片時會補畫在左上角
留給它們的空白處。在這之前擷取的圖片，可以執行
`cargo test --bin oxidemerge window_buttons_for_doc_pictures -- --ignored`，替 `docs/images` 與
`images` 中的整個視窗截圖補上按鈕；已經有按鈕的圖片不會再改。

在 Windows 與 Linux 上，帶有程式圖示與名稱的視窗標題列也是系統畫的，同樣不在圖片裡，所以擷取圖片時，選單列會
以 macOS 放在那裡的小標誌開頭，三個系統的圖片都以同樣方式標出程式。和 macOS 一樣，視窗窄到放不下所有指令時，
標誌會先省略。

若要看出時間花在哪裡，建置時加上 `PERF_LOG=1`（`make release PERF_LOG=1`、`make opt-size PERF_LOG=1` 或
`make appimage PERF_LOG=1`），並設定 `OXIDEMERGE_PERF_LOG=1`（輸出到 stderr）或
`OXIDEMERGE_PERF_LOG=/path/to/file`（附加寫入檔案）。未設定 `PERF_LOG=1` 的建置不含這份記錄。
執行時 `0` / `false` / `no` 也保持關閉。
約每秒會寫出 `perf frame_ms avg=… min=… max=… p50=… p95=… p99=… fps=… n=…`，以及每種工作的
`perf section=… avg_ms=… max_ms=… n=… bytes=…`。耗時 20ms 以上的步驟會另外寫一行
`perf op=… ms=… bytes=… mib_s=…`，並附上說明欄位。帶有 `total=1` 的是整段步驟，區段摘要與
其餘各列是其中的部分，要加總的是這些部分。合併遠端伺服器上的檔案時，記錄會分開連線
（`remote.connect`，`total=1`：TCP、交握、登入、SFTP，或沿用既有連線）、下載（`open_ms`、
`read_ms`、`write_ms`、`reads`）、差異與合併（`lines`、`rows`、`merged`、`conflicts`）、本機儲存
（`encode_ms`）和上傳（`remote.upload`，`total=1`：`send_ms`、`read_ms`、`fsync`、`verify`、
`rename`）。比較 `read_ms` 與 `send_ms`，或看到很長的 `verify`，即可分辨時間是花在網路上、本機磁碟，
還是伺服器把檔案讀回來核對。比較這台機器上已有的檔案時，開啟若耗時 20ms 以上會寫 `compare.open`
（`total=1`、`panes`、`lines`、`rows`）。`remote.connect.tcp` 是直接連線，或跳板主機開出的通道；
跳板主機自己的登入另有各列。耗時 20ms 以上的步驟各自一行：`diff.prepare`、`diff.intern`、
`diff.anchors`、`diff.align`（`anchors`）、`diff.moved`，接著是 `compare.formats`、
`compare.columns`、`compare.table`、`compare.layout` 與 `compare.prettify`。`diff.compute`
（`total=1`）是這些差異步驟的合計，`diff.rediff`（`total=1`）則是差異再加上其後的工作。自動合併以
`merge.auto`（`total=1`）記錄整次命令，`merge.missing` 記錄尋找結果缺少的變更，`merge.apply`
（`blocks`）記錄寫入這些變更。資料夾比較以 `folder.compare`（`total=1`、`roots`、`items`）記錄掃描，並為
每個耗時 20ms 以上的檔案寫 `folder.compare.file`（`total=1`、`path`、`method`、`bytes`）。多個工作
同時進行時，這些檔案列的時間會重疊。資料夾合併以 `folder.merge`（`total=1`、`steps`、`done`）記錄。
一幀的時間涵蓋該視覺幀內每一次 egui 版面配置 pass。切換離開分頁時會釋放可重建的版面、inline／
highlight、貼圖與標記快取，以減輕多大型分頁的記憶體；文件、差異、復原與導覽狀態會保留。工具 →
比較診斷可說明文字比較的原始位元組、編碼、換行、生效規則，以及忽略／有效差異，並可附表格／樹狀／來源列
（`src/core/diagnostics.rs`；見使用者指南「比較診斷」）。工具 → 操作歷史列出未完成的同步日誌與遺留工作階段快照
（`src/core/operation_history.rs`）。詳見 `src/perf_monitor.rs`。

### Docker 測試環境

在任何裝有 Docker 的電腦上（包括 Mac），都可以執行 `scripts/docker-test.sh`（或 `make docker-test`）
來檢查 Linux。容器定義於 [docker/Dockerfile](../docker/Dockerfile)，會執行 Clippy（`-D warnings`）、完整測試、
發行版本建置，以及在 Xvfb 上的命令列與視窗檢查；測試與持續整合相同，以**發行**模式建置。這與在主機桌面上執行
`make test` 不同：`make test` 是**除錯**建置，不會執行 Clippy；而 Plasma 或 GNOME 工作階段使用的字型、DPI
與縮放，也可能與容器的 Debian Bookworm + Noto + Xvfb 環境不同，因此對版面敏感的視窗測試可能在一邊失敗、
在另一邊通過。
測試以一般使用者身分執行。容器也會啟動實際的伺服器（[docker/servers.sh](../docker/servers.sh)），
並安裝 Subversion 與 Mercurial，執行一般 `cargo test` 會略過的測試：

- OpenSSH：以金鑰登入、金鑰密碼、主機憑證、跳板主機與 `ProxyCommand`，以及透過 PAM
  的鍵盤互動式登入。
- vsftpd 與 ProFTPD：FTP、明確與隱含 FTPS、主動模式，以及用戶端憑證。
- Dante 與 tinyproxy：透過 SOCKS5 與 HTTP CONNECT 代理伺服器（需登入與不需登入）使用 SFTP、FTP 與
  FTPS。
- Subversion 與 Mercurial：以實際的工作複本與修訂版本比較。

Cargo 以離線方式執行，使用已下載到 `~/.cargo/registry` 的套件；在新電腦上，請先執行
`cargo fetch --locked`。第一次建置容器時需要網路。建置結果保存在 Docker volume
（`oxidemerge-test-*`）中，之後的執行會比較快。每項檢查的記錄寫在 `out/docker/linux`。若 Docker
可用的記憶體不多，請將 `CARGO_BUILD_JOBS` 設為較小的數字。

### 效能測試

效能測試不包含在 `cargo test` 中。請執行 `make bench`（套件用的 `release-size` 設定檔）或
`make bench-quick`（`--release`），或參閱 [效能測試說明](benchmarks.md)（英文）了解方法、變數與參考
結果。輸出寫入 `target/bench/`。`SAVE=path` 會寫入基準，並附上機器、commit 與本次執行的設定；`BASELINE=path` 只與基準比較，不會改寫該檔。
`target/bench/results.md` 的表格列出中位數，表格下方則列出每次執行回報的內容。文字檢視工作負載在計時階段後會附帶
閒置 CPU 取樣；folder-merge 與 merge-verify 工作負載會寫入檔案並等待寫入磁碟，因此也會量到磁碟機的速度。

## 持續整合

[持續整合工作流程](../.github/workflows/ci.yml)不會在每次推送或合併請求時執行。它每天檢查一次
`main`，並在推送發行標籤與手動執行時執行所有檢查。

| 觸發時機 | 執行內容 |
| --- | --- |
| 每天在 `main` 上，台北時間 17:00（UTC 09:00） | 執行自上次通過的每日執行以來的變更可能影響的檢查（請參閱下一個表格），以及相依套件檢查。 |
| 推送發行標籤 | 在 Windows x64 與 Arm64、Linux x64 與 Arm64，以及 macOS 上執行 Clippy、完整測試、建置發行版本，並檢查命令列與視窗行為，同時產生及驗證所有套件，完成後發布版本。 |
| 手動執行 | 在您選擇的分支上執行與發行標籤相同的檢查。開啟 `packages`（預設開啟）時也會產生並驗證所有套件，但不會發布；開啟 `stress_cases` 或 `benchmarks` 可執行更多隨機測試案例或效能測試。 |

合併請求不會自動檢查。若要檢查某個分支，請從 Actions 分頁手動執行，或使用 GitHub 命令列工具：

```sh
gh workflow run ci.yml --ref <branch>
```

每日執行會將 `main` 與上次通過的每日執行所用的提交比較。某天失敗時，隔天會連同之後的提交再檢查一次。
`changes` 工作會以 `scripts/classify-changes.sh` 依變更的檔案決定執行內容，其中的各種情況由一項文件測試檢查：

| 變更的檔案 | 執行內容 |
| --- | --- |
| 程式碼：`src/`、`tests/`、`lang/`、`samples/`、`assets/`、`images/`、`build.rs`、`build_info.rs`、`Cargo.toml`、`Cargo.lock`、`scripts/gui-smoke.sh`，以及最後一列未列出的任何檔案 | 在 Linux x64 上執行 Clippy、完整測試、建置發行版本，並檢查命令列與視窗行為。 |
| `README.md`、`README_zh-TW.md`、`CHANGELOG.md`、`SECURITY.md`、`samples/README.md`、`docs/dist/` 與 `docs/pdf/` 以外的 `docs/` 檔案（包括圖片）、`scripts/doc-screenshots.sh` 或 `scripts/docs-html.sh` | 將使用者指南轉譯為 HTML，並執行讀取文件的測試（[文件檢查](#文件檢查)）；同時變更了程式碼時，這些測試由 Linux 工作與其他測試一起執行。 |
| `.github/workflows/ci.yml`、`scripts/classify-changes.sh` | 以上兩者。 |
| `docs/dist/` 與 `docs/pdf/`（PDF 及其佈景主題）、`LICENSE`、`Makefile`、`docker/`、`scripts/` 與 `.github/` 中的其他檔案、`samples/web/README.md`，以及 `tests/fixtures/` 中的 README | 除相依套件檢查外不執行任何檢查。 |

沒有新的提交時，只執行相依套件檢查。無法列出變更的檔案時（尚無通過的每日執行、強制推送移除了該次執行的提交，
或變更了 300 個以上的檔案），會執行每日執行的所有檢查。

其他說明：

- Windows 與 Linux 的視窗檢查使用 Mesa 軟體繪圖，Linux 另使用 Xvfb。
- 測試失敗時，輸出內容會保留在工作流程執行結果的 `test-output-*` 檔案中。
- 另有一項 `cargo deny` 工作會檢查相依套件。發現新的安全公告時，手動執行只會發出警告，發行標籤與每日執行則會失敗。`make deny` 會執行相同的檢查。
  請參閱 [SECURITY.md](../SECURITY.md)（英文）。
- 額外的隨機測試與效能測試為選用項目，版本發布不受其結果影響。

### 套件

推送發行標籤，以及開啟 `packages` 的手動執行，都會產生並驗證下列套件：

- **Windows x64 與 Arm64：** 免安裝 ZIP 與 Inno Setup 安裝程式皆包含 `oxidemerge.exe`、
  `oxidemerge.com`（[啟動器](#windows-啟動器)）、`LICENSE`，以及 `assets/themes` 中的主題檔
  （放在 `themes` 資料夾）。CI 會檢查兩個程式的處理器架構並實際啟動，也會驗證兩種安裝範圍的檔案、桌面捷徑與解除安裝。
- **Linux x64 與 Arm64：** 在 Ubuntu 22.04 上建置的 TAR.GZ 套件。會實際啟動程式，
  並確認不會變更設定。
- **Linux AppImage：** 在使用 glibc 2.28 的 AlmaLinux 8 上建置。套件內含 X11 擴充、Wayland 游標與鍵盤函式庫，
  系統缺少這些函式庫時才會使用；`libxkbcommon` 與 `libxkbcommon-x11` 會一併取用，兩者皆來自系統或皆來自套件。
  依照 AppImage 的 excludelist，套件不含 glibc、libstdc++ 以及所有具備顯示環境的系統都有的 X11 與 Wayland
  基本用戶端函式庫（`libX11`、`libX11-xcb`、`libxcb`、`libwayland-client`）。每個套件都帶有 AppStream
  中繼資料（`assets/oxidemerge.appdata.xml`），供軟體中心與 AppImageHub 使用；系統缺少這些基本函式庫而無法開啟視窗時，
  OxideMerge 會指出要安裝哪些套件（AppRun 會告訴它缺少哪些）。兩種處理器架構都會在 Ubuntu 22.04、AlmaLinux 8 與 AlmaLinux 8.4 上檢查：
  先在沒有這些基本函式庫時，確認視窗啟動會指出要安裝的套件、命令列則不會；
  再只安裝這些基本函式庫，檢查函式庫載入與命令列行為，最後加裝 Xvfb 與 Mesa 檢查視窗啟動。
  在 Ubuntu 上，還會以系統的 `libxkbcommon`（但沒有 `libxkbcommon-x11`）再檢查一次視窗啟動，並驗證桌面項目檔與
  AppStream 中繼資料。AlmaLinux 8.4 取自其封存庫，內含 Mesa 20.3，
  因此在其上的視窗啟動會以軟體繪製器檢查下方的 glutin 修補；若其 Mesa 為 21 或更新版本，
  該工作會失敗。每個 AppImage 都內嵌指向 GitHub 發行版本的更新資訊，其 `.AppImage.zsync`
  檔案也會一併發布，讓 AppImageUpdate 可以更新它；測試會檢查這兩者。正式版本追蹤 `latest`，
  即 GitHub 標示為最新的版本；發行工作只會將版本號最高的正式版本標示為最新（`scripts/release-latest.sh`，
  其案例由 `scripts/release-latest.sh --test` 檢查），因此舊版本線的修補版不會讓使用者退回。
  發布後，每個發行工作都會再次將此標示設為版本號最高的正式版本，因此同時執行的兩個發行工作最後仍會得到正確結果；
  這也會取代在 GitHub 上手動設定的標示。若該步驟重試後仍失敗，請以儲存庫與版本號最高的正式版本標籤手動設定：

  ```sh
  repo=kuopinghsu/OxideMerge tag=v0.9.14
  id=$(gh api "repos/$repo/releases/tags/$tag" --jq .id)
  gh api -X PATCH "repos/$repo/releases/$id" -f make_latest=true
  ```

  版本號含 `-` 的預覽版本或未加標籤的建置則追蹤 `latest-all`，即最近發布的版本，
  不論正式或預覽：會更新到先發布的下一個預覽版本或正式版本，但在其後發布的舊版本線修補版也會成為更新目標。
  `scripts/package-appimage.sh` 使用 `GITHUB_REPOSITORY` 所指的儲存庫（CI 之外為
  `kuopinghsu/OxideMerge`），`UPDATE_INFORMATION` 可取代更新資訊，設為空字串則不內嵌。
- **macOS：** 以 DMG 套件提供的通用應用程式，由 `scripts/macos-sign.sh` 簽署：
  沒有簽署機密時採用臨時簽署；五個 `MACOS_*` 機密都設定時，則以 Developer ID 簽署、
  公證並裝訂（請參閱 [macOS 簽署](macos-signing.md)）。會驗證 Apple 晶片與 Intel 兩種程式碼，並透過
  Rosetta 測試 Intel 程式。接著 `scripts/macos-install-check.sh` 會像下載的檔案一樣，從 DMG
  安裝應用程式（安裝到獨立的「應用程式」資料夾並加上隔離標記），檢查 Gatekeeper
  的判定（臨時簽署時應被拒絕，Developer ID 簽署時應被接受為已公證），依 README 的說明清除標記，
  執行程式後再移除，並確認沒有留下任何檔案。若該 Mac 已關閉 Gatekeeper，只會發出警告；在 CI
  中會先開啟 Gatekeeper，無法開啟時即失敗（`INSTALL_CHECK_GATEKEEPER=require`）。
- **說明文件：** 英文與繁體中文 PDF 指南。若字型缺少所需字元，文件建置會失敗。

Windows 與 Linux 的 Arm64 套件會在實體 Arm 架構電腦上建置與測試，而非使用模擬環境。

發布前，發行工作會以 `scripts/check-release.sh` 檢查下載的每個套件：壓縮檔必須能列出內容並解壓縮，
AppImage 與 DMG 必須帶有其格式標記，每個 `.zsync` 檔案必須指向旁邊的 AppImage 並列出其大小與
SHA-1，PDF 必須完整。之後會將 `SHA256SUMS` 與套件一併發布。

### 為 Mesa 21 之前的版本修補 glutin

在 Mesa 早於 21 的系統（RHEL 8.4）上使用軟體繪製器時，glutin 呼叫的 `glXSwapIntervalEXT`
會執行到繪製器沒有的函式，視窗在開啟時當掉。截至 2026 年 11 月，glutin 的 `master` 分支仍有此問題。
本儲存庫不保留 glutin 的複本：AppImage 工作會在建置前執行 `scripts/patch-glutin.sh`，由它將
`scripts/patches/glutin-<version>-mesa-swap-interval.patch` 套用到 Cargo 已下載的 glutin。

- 此修補變更 `src/api/glx/surface.rs` 中的 `set_swap_interval`。列出 `GLX_MESA_swap_control`
  時（只有 Mesa 會列出），glutin 只使用 `glXSwapIntervalMESA`。驅動程式無法設定間隔時，Mesa
  會從中傳回錯誤；eframe 會記錄一則警告，視窗照常開啟，只是沒有垂直同步。其他驅動程式（例如 NVIDIA）
  仍使用 `glXSwapIntervalEXT`。
- 指令稿修補的是 `$CARGO_HOME/registry/src`，因此 `Cargo.toml` 與 `Cargo.lock` 維持提交時的內容，
  加上標籤的建置仍會得到發行版本標記。使用相同 `CARGO_HOME` 建置的所有專案都共用這份複本：只在 CI
  與擁有獨立 registry 磁碟區的 AppImage 容器中執行此指令稿。 `make appimage` 在 Docker 中建置時，
  會在該容器中執行它。
- 下載的 crate 檔案變更後，Cargo 不會重新建置它，因此指令稿也會刪除 glutin 在 `PROFILE` （預設為
  `release-size`）下的建置產物。再次執行不會有其他作用。
- 無法設定交換間隔時，視窗就沒有垂直同步。以軟體繪製 OpenGL 時（`GL_RENDERER` 為 llvmpipe、softpipe
  或 swrast）， OxideMerge 會讓每個畫面至少間隔一個 60 Hz 畫面，非由輸入引發的畫面（例如轉圈圖示）則至少
  間隔一個 30 Hz 畫面，因此動畫不會以處理器的最大速度繪製。此時它也會關閉動畫，效果如同「減少動態效果」選項，但不會變更該選項：每個畫面都是由處理器
  繪製整個視窗，經由遠端桌面時還要透過網路傳送，因此跳到遠處的差異時捲動的十幾個畫面可能要花上數秒。
- 在透過網路傳送的 X11 顯示上（如 `ssh -X` 與 `ssh -Y` 所設定：`DISPLAY` 指名主機，例如
  `localhost:10.0`，且未設定 `WAYLAND_DISPLAY`；在會移除 `SSH_CONNECTION` 的 `sudo` 下也是如此；在 WSL
  中則只限於 SSH 工作階段，因為 VcXsrv 等 Windows 上的 X 伺服器是以位址指名），畫面之間至少間隔十分之一
  秒，且動畫關閉。非由輸入引發的畫面（例如轉圈圖示或檢查進行中的工作）至少間隔四分之一秒；回應輸入的畫面只與上一個回應輸入的畫面保持間隔，因此在轉圈圖示的畫面等待時按下的鍵，會在該畫面之後立即繪製。每個畫面都是
  整個視窗，以軟體繪製 OpenGL 時就是數 MB 的像素，因此按鍵的按下、放開與修飾鍵的變更會合併在同一個畫面
  中。`ssh -C`（或 `Compression yes`）幫助很大：畫面大多是單色區塊，壓縮效果很好。在使用者自己的電腦上以 OxideMerge 透過 SFTP 比較檔案，或使用 NoMachine、X2Go、VNC 等遠端桌面，
  會快得多。
- TAR.GZ 套件不會修補。它們需要比 RHEL 8 更新的 glibc，本來就無法在其上執行。直接以 `cargo build`
  建置的程式也不會修補。

`Cargo.lock` 改用其他 glutin 版本時，指令稿會以「No patch for glutin <version>」停止；
修補無法套用時，則以「does not apply」停止。為新版本製作修補檔：

1. 在儲存庫外解開該版本，並保留一份檔案複本：

   ```sh
   cargo fetch --locked
   mkdir -p /tmp/glutin && cd /tmp/glutin
   cp -r ~/.cargo/registry/src/index.crates.io-*/glutin-<version> a
   cp -r a b
   ```

2. 在 `b/src/api/glx/surface.rs` 中做上述變更：在 `set_swap_interval` 裡，將下列區塊放在
   `GLX_EXT_swap_control` 區塊之前，並刪除其後原有的 `GLX_MESA_swap_control` 區塊：

   ```rust
   if self.display.inner.client_extensions.contains("GLX_MESA_swap_control") {
       unsafe {
           applied = extra.SwapIntervalMESA(interval as _) != glx::BAD_CONTEXT as _;
       }
       return if applied { Ok(()) } else { Err(ErrorKind::BadContext.into()) };
   }
   ```

3. 以從 crate 開始的路徑寫出修補檔，並刪除舊的修補檔：

   ```sh
   diff -u a/src/api/glx/surface.rs b/src/api/glx/surface.rs |
       sed '1,2s/\t.*//' > <repository>/scripts/patches/glutin-<version>-mesa-swap-interval.patch
   ```

4. 在 Mesa 20.3 或 RHEL 8.4 本身上，強制使用軟體繪製器檢查視窗。未修補時，
   視窗開啟時會發生記憶體區段錯誤；修補後可正常開啟：

   ```sh
   WAYLAND_DISPLAY= LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe ./oxidemerge-*.AppImage
   ```

若 glutin 本身修正了此問題，請刪除修補檔、指令稿，以及 `.github/workflows/ci.yml` 與
`docker/appimage.Dockerfile` 中執行它的步驟。

### 修補過的標題列程式庫

GNOME 不會為 Wayland 視窗提供標題列，因此由 winit 以 sctk-adwaita 這個 crate 繪製。原版只使用 GNOME
的標題字型：中文、日文與韓文名稱，以及 Ubuntu 上名稱之間的 `↔`，都會顯示為空白方框。
`vendor/sctk-adwaita` 是 0.10.1 版的複本，遇到標題字型沒有的字元時，會以 Fontconfig 的 `fc-match`
找出可用的字型。`Cargo.toml` 中的 `[patch.crates-io]` 讓每次建置都使用它，因此所有套件都包含此修補。

- 此 crate 本身的 `crossfont` 功能也能顯示這些名稱，但會連結 Fontconfig：缺少該程式庫時，連命令列都
  無法啟動，而套件必須能啟動（請參閱[套件](#套件)）。
- 變更位於 `src/title/ab_glyph_renderer.rs`。`src/lib.rs` 會關閉複本的警告；Cargo 只會隱藏下載的 crate
  的警告，否則每次在 Linux 上建置都會顯示這些警告。複本不含此 crate 的範例與變更記錄，並有自己的 README。
  若要查看與原版的所有差異：

  ```sh
  mkdir -p /tmp/sctk && cd /tmp/sctk
  curl -fsSL https://static.crates.io/crates/sctk-adwaita/sctk-adwaita-0.10.1.crate | tar -xz
  diff -ru sctk-adwaita-0.10.1 <repository>/vendor/sctk-adwaita
  ```

- 此 crate 的後續版本可自行找出其他字型（`cosmic-text`，自 0.11.1 起），但 winit 0.30 使用 0.10 版。
  winit 改用後續版本時，Cargo 會停止使用此複本而不顯示錯誤，此時測試
  `the_title_bar_is_drawn_by_the_patched_library` 會失敗。屆時請改用此 crate 本身的功能，並刪除
  `vendor/sctk-adwaita`、`[patch.crates-io]` 與該測試，或將此變更移植到新版本。
- 變更此處後，請在使用 Wayland 的 GNOME 上，以中文、日文與韓文檔名，在淺色與深色主題、100% 與 200%
  縮放下查看標題列。沒有測試會繪製它。

## 文件維護

### 各文件負責的內容

每項事實都由一份文件負責說明，其他文件只做簡短摘要並連結過去，讓變更只需要在一個地方進行。

| 文件 | 負責說明 |
|---|---|
| `docs/user-guide.adoc`、`docs/user-guide.zh-TW.adoc` | 每個檢視、選單命令與選項的用法；結束代碼；與版本控制系統的整合；已知限制 |
| `docs/supported-formats.md`、`docs/supported-formats.zh-TW.md` | 各種檔案類型的比較方式、哪些可以編輯與儲存，以及其限制 |
| `docs/analysis-guide.md` | 分析工具、合併檢查與資料夾合併復原的確切規則與限制 |
| `docs/OxideMerge_Feature_Comparison.md`、`docs/OxideMerge_Feature_Comparison.zh-TW.md` | 與其他產品的比較評等；每次變更附上日期的依據與資料來源只列在英文版 |
| `docs/benchmarks.md` | 量測到的效能，以及每次執行的機器、建置與方法 |
| `CHANGELOG.md` | 各版本的變更，以及尚未發行的內容 |
| `README.md`、`README_zh-TW.md` | 附連結的簡短概覽；不放其他文件沒有的細節 |
| `docs/development.md`、`docs/development.zh-TW.md` | 建置、測試、持續整合與版本發布 |
| `SECURITY.md` | 信任的外部程式、憑證，以及如何回報安全性漏洞 |
| `docs/terminology.md` | 介面標籤以外的英文與繁體中文用語對照 |
| `docs/feature-evidence.md` | 讀我檔案或功能比較提到的每項功能：是否已發行、背後的程式碼與測試、說明它的章節，以及尚待處理的文件問題 |

### 功能變更時

請在修改程式的同一次變更中：

1. 在 `CHANGELOG.md` 的 `Unreleased` 下新增項目。
2. 同時更新英文與繁體中文使用者指南中負責該功能的章節，選單名稱請依各語言介面的顯示（`lang/*.json`）。
3. 若檔案類型、檢視或可儲存的內容有所變更，請更新支援的格式頁面；新增檔案類型時，也請在其
   「可試用的範例」中加入一組範例。
4. 若保證或限制有所變更（驗證、復原、分析規則），請更新分析指南與兩份使用者指南的限制，並確認讀我檔案
   仍然一致。
5. 若評等可能改變，請在功能比較中新增附日期的修訂說明。只有在查閱其他產品目前的文件後，才能修改該產品
   的欄位，並記錄所查閱的版本。評等描述的是產品表格中的版本，也就是 `main` 上的版本；發布之前，
   頁面開頭會標示該版本尚未發行。最新發行版本完全或部分缺少的功能請加上 ᴺ，並在修訂紀錄中列出該版本的
   評等。中文版也要做相同的變更；完整的修訂紀錄與資料來源只有英文版。
6. 若讀我檔案或功能比較提到的功能有新增、變更或移除，請更新[功能佐證清冊](feature-evidence.md)中的該列：狀態、
   程式碼、測試與說明它的位置。
7. 更新因這次變更而不再正確的圖片（`make update-snapshots` 請參閱[視窗測試](#視窗測試)），
   `docs/images/en/` 與 `docs/images/zh-TW/` 中的檔名要相同。
8. 執行 `make docs-check`。使用者指南有變更時，可用 `make docs-html` 查看轉譯結果。

合併請求會列出這些步驟（[合併請求範本](../.github/pull_request_template.md)）。

讀我檔案與使用者指南描述的是 `main`。差異會造成影響時，請明確說明，而不要留下使用最新發行版本的使用者
無法重現的說法：在讀我檔案中，請為最新發行版本沒有的功能標上版本，例如 *（0.9.14）*，檔案開頭的提示會說明其意義。

讀我檔案依讀者的目標說明 OxideMerge 的功能，每項一兩行，並連結到有詳細說明的章節。新的選項、表格或限制請寫在
使用者指南中，而不是讀我檔案。

### 維持文件正確

`make docs-check` 的測試只能找出程式可以判斷的問題，其餘由人在下列時機檢視：

| 項目 | 時機 | 做法 |
|---|---|---|
| 範例，以及文件所述的範例結果 | 範例或其結果改變時 | 既有的範例保持不變：工作流程、圖片與他人的筆記都依賴它們。新功能請新增範例，並在 `samples/README.md` 加上說明。若程式現在得出不同的結果，請在同一個提交中，修改每份文件裡提到該結果的句子與測試中的預期結果，並記錄在變更紀錄中 |
| 功能比較中的其他產品 | 發行之前（只修正錯誤的版本除外）。上次審閱早於前一個版本的發行日期時，`make release-check` 會發出警告 | 在「資料來源」所列的頁面，查看各產品自產品表格所列版本以來的變更，並檢查受影響的列。記錄版本與日期；每個改變的欄位都要在英文版的 *Revision notes* 中加上一列，寫明原本與新的評等，以及作為依據的頁面。保留較舊的紀錄。沒有頁面能確認的評等請標示為 `?`，不要猜測 |
| 入門步驟與「疑難排解」 | 發行之前 | 以剛取得套件的新使用者身分，照著讀我檔案的快速入門與指南的「第一次比較」操作一遍。閱讀上次發行以來新增的議題與討論，將文件本來可以解答的議題加上 `documentation` 標籤，並修正讀者最先查看的地方。只有在有人遇到某個症狀，或程式會顯示某個訊息時，才在「疑難排解」中新增項目 |
| 效能評測 | 變更使某項工作明顯變快或變慢時 | 在同一部機器上輪流執行兩個版本的程式（請參閱[效能評測](benchmarks.md#time-gate)），並註明日期、提交與建置方式 |
| [功能佐證清冊](feature-evidence.md)中的狀態 | 每次發行時 | 將這次發行加入的功能設為 *released*，並確認所列的測試仍然檢查該列所述的內容 |

**出現在多份文件中的表格**以人工撰寫，再由測試比對，而不是自動產生：兩份功能比較、兩份支援的格式頁面，
以及兩份指南中的選項與快速鍵。這些表格的附註是兩種語言的句子，GitHub 也會直接顯示原始檔案，而測試已能指出
不一致的欄位。只有在第三個地方也需要相同內容時，才考慮自動產生。

### 寫作風格

- 句子簡短直接，並在規則所在之處說明每個例外。
- 描述程式做了什麼，而不是說它比其他產品好。
- 命令列選項、路徑、檔案格式、JSON 鍵與程式碼在各語言中都保持原樣。
- 兩種語言都使用[用語對照](terminology.md)中的用語；選單、按鈕與選項名稱一律照抄 `lang/*.json`。
- 範例只使用虛構的檔案：文字與圖片中都不要出現家目錄、使用者名稱、伺服器、憑證或私人儲存庫。
- 說明檢查無法確認的事項：能解析的合併結果不代表能建置，空白的影響報告也不能證明沒有任何影響。

## 版本發布

### 發布規則

- 推送 `v0.9.14` 這類標籤時，會將套件發布到 GitHub 的發行頁面。
- 標籤必須與 `Cargo.toml` 中的版本一致，並由 `v` 與以點分隔的數字組成（例如 `v1.2.3`），
  可再加上預先發行部分（例如 `-rc1`）。第一個持續整合工作會檢查這一點，因此 `v1.2.3+build1`
  這類標籤會在建置任何套件之前失敗。
- `CHANGELOG.md` 必須有該版本的段落。
- 含有 `-` 的標籤（例如 `v1.0.0-rc1`）會發布為預先發行版本。

發行說明取自變更紀錄中對應的段落，後面附上下載說明。工作流程只會讀取變更紀錄，不會修改它。

發布前，工作流程會確認該版本尚未發布，並確認所有預期的套件都已產生，且沒有多餘的檔案。
每個版本都會註明建置時使用的原始碼提交，GitHub 也會列出每個檔案的 SHA-256 檢查碼。以 0.9.14 版為例，
發行版本只包含下列檔案，其中 `SHA256SUMS` 列出其他檔案的檢查碼：

```text
oxidemerge-0.9.14-aarch64.AppImage
oxidemerge-0.9.14-aarch64.AppImage.zsync
oxidemerge-0.9.14-linux-arm64.tar.gz
oxidemerge-0.9.14-linux-x64.tar.gz
oxidemerge-0.9.14-macos-universal.dmg
oxidemerge-0.9.14-user-guide.pdf
oxidemerge-0.9.14-user-guide.zh-TW.pdf
oxidemerge-0.9.14-windows-arm64-setup.exe
oxidemerge-0.9.14-windows-arm64.zip
oxidemerge-0.9.14-windows-x64-setup.exe
oxidemerge-0.9.14-windows-x64.zip
oxidemerge-0.9.14-x86_64.AppImage
oxidemerge-0.9.14-x86_64.AppImage.zsync
SHA256SUMS
```

AppImage 一律用於 Linux，所以依 AppImage 的命名慣例，檔名只標示處理器架構（`x86_64` 或 `aarch64`）；
`.tar.gz` 則保留 `linux-x64` 與 `linux-arm64`。

### 發布新版本

以下以 `0.9.14` 版為例，請改為您要發布的版本號。

1. 修改 `Cargo.toml` 中的 `version`，再執行 `cargo build` 更新 `Cargo.lock`。
2. 檢查 `CHANGELOG.md` 中 `0.9.14` 的段落，將標題中的 `Unreleased` 改為 `YYYY-MM-DD`
   格式的發行日期。將兩份使用者指南開頭的 `:revnumber:` 與 `:revdate:` 改為該版本與日期，GitHub 會顯示這兩項。
3. 執行 `make fmt-check ci`，並以 `scripts/release-notes.sh 0.9.14` 檢查發行說明。接著檢查文件
   （請參閱[文件維護](#文件維護)）：
   - 從兩份讀我檔案（包括功能旁的 *（0.9.14）* 標記）、兩份使用者指南（包括修訂紀錄中 0.9.14 的那一列）、支援的格式頁面與兩份功能比較的開頭，
     移除將 0.9.14 標示為尚未發行的說明（以及表格與圖例中的 ᴺ，評等維持不變）。
     兩份功能比較的產品表格中，版本旁也要改為發行日期。`make release-check` 會列出尚未處理的部分。
   - 檢視自上次發行以來有變更之處的圖片；不再符合目前程式的圖片，請以 `make update-snapshots` 重新拍攝。
   - 這次發行改變的每項評等，都要在功能比較中加上註明日期的審查說明。
   - 依照[維持文件正確](#維持文件正確)，檢查其他產品、入門步驟與「疑難排解」。
   - 執行 `make docs-html` 並檢視頁面，再執行 `make docs-links`。
   - 執行 `make user-guide-pdf`，讓 `docs/dist/` 中的指南顯示新版本。
4. 提交並推送到 `main`。在 `main` 上手動執行持續整合工作流程（會檢查所有平台與套件），並等待它通過：

   ```sh
   gh workflow run ci.yml --ref main
   ```

5. 為通過檢查的提交加上標籤，並推送標籤。加上標籤前，請先以 `git log -1 --oneline` 確認 `HEAD`
   就是通過檢查的提交。

   ```sh
   git tag -a v0.9.14 -m "OxideMerge 0.9.14"
   make release-check
   git push origin v0.9.14
   ```

   `make release-check` 會執行持續整合在打包標籤前做的檢查：標籤必須與 `Cargo.toml` 中的版本相符，
   `CHANGELOG.md` 有該版本的說明與發行日期，文件已不再將該版本標示為尚未發行，且兩份功能比較評等的是該版本。
   若其他產品上次檢查的日期早於前一個版本，只會發出警告，不會失敗。`HEAD` 有這個標籤後，`make ci` 也會執行這項檢查。

6. 工作流程完成後，檢查 GitHub 上的新發行版本，確認所有套件與 PDF 指南都已提供。
7. 在 `CHANGELOG.md` 中為下一個版本加入 `Unreleased` 段落，之後的變更都記錄在這裡。

### 修正建置失敗的版本

工作流程只會在所有建置與測試工作都通過後才發布版本。因此，若發行標籤的其中一項建置或測試工作失敗，
就不會發布任何內容，您可以從修正後的提交，重新發布同一個版本。以下以 `v0.9.14` 為例，
請改為建置失敗的版本號。

1. 確認 GitHub 上沒有 `v0.9.14` 的發行版本：

   ```sh
   gh release view v0.9.14
   ```

   此指令需要已登入的 GitHub 命令列工具，且必須回覆 `release not found`。
   您也可以到[發行頁面](https://github.com/kuopinghsu/OxideMerge/releases)確認。若該版本已存在，
   即使只有部分檔案，也請勿移動標籤，改依 [修正已發布的版本](#修正已發布的版本)處理。

2. 在 `main` 上修正問題。`Cargo.toml` 與變更紀錄中的版本維持 `0.9.14`；若發行日期改變，
   請更新變更紀錄標題中的日期。執行 `make fmt-check ci`，並以 `scripts/release-notes.sh 0.9.14`
   檢查發行說明，再提交並推送到 `main`。在 `main` 上手動執行持續整合工作流程（`gh workflow run ci.yml --ref main`），
   並等待它通過。

3. 將標籤移到修正後的提交，再重新推送：

   ```sh
   git switch main
   git pull --ff-only origin main
   git log -1 --oneline
   git tag -a -f v0.9.14 -m "OxideMerge 0.9.14"
   git push --force origin v0.9.14
   ```

   `git log` 顯示的必須是通過檢查的提交。推送標籤後，會為修正後的提交重新執行工作流程。

   請勿對舊標籤失敗的執行結果使用「**Re-run jobs**」（重新執行工作）。該次執行會建置舊的提交，
   可能以移動後的標籤發布舊的套件。

4. 工作流程完成後，檢查 GitHub 上的新發行版本，確認所有套件與 PDF 指南都已提供。

若建置再次失敗，請重複步驟 2 到 4。其他複本仍保有舊標籤，可執行 `git fetch --tags --force` 更新。

### 修正已發布的版本

版本發布後，請勿再變更。使用者已下載的套件，必須始終與公布的檢查碼相符；
工作流程也會拒絕發布已存在的版本。請改為發布新的修補版本：

1. 在 `main` 上修正問題。
2. 以下一個修補版本號（例如 `0.9.13` 之後使用 `0.9.14`）依照[發布新版本](#發布新版本)的步驟操作，
   並在新版本的變更紀錄段落中說明修正內容。

請保留舊標籤與舊版本已發布的檔案。
