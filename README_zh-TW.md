# <img src="images/icon.png" alt="" width="40" align="top"> OxideMerge

[English](README.md) | 繁體中文

**看清每一處差異，掌握每一次合併。**

OxideMerge 是免費且開放原始碼的桌面程式，可在 Windows、macOS 與 Linux 上比較及合併檔案與資料夾。程式使用 Rust 與 [egui](https://github.com/emilk/egui) 工具組開發，採用 [MIT 授權條款](LICENSE)，名稱取自鐵鏽的成分「氧化鐵」。

<img src="images/banner.jpg" alt="Windows、macOS 與 Linux 上的 OxideMerge" width="560">

**[下載最新版本](https://github.com/kuopinghsu/OxideMerge/releases/latest)** ·
[使用者指南](docs/user-guide.zh-TW.adoc)（[PDF](docs/dist/oxidemerge-user-guide.zh-TW.pdf)） ·
[支援的格式](docs/supported-formats.zh-TW.md) ·
[變更紀錄](CHANGELOG.md)（英文）

本說明與各指南描述的是 `main` 分支。下文標示 *（0.9.13）* 的內容，以及[變更紀錄](CHANGELOG.md)中列於
**0.9.13（Unreleased，尚未發行）** 的內容，尚未包含在 0.9.12 的下載版本中。

**從哪裡開始**

- **第一次使用 OxideMerge：** 先[安裝](#安裝)，試試[快速入門](#快速入門)，再[選擇工作流程](docs/user-guide.zh-TW.adoc#workflows)。
- **指令碼、持續整合與版本控制：** [命令列](#命令列)、[Git 與其他系統](#git-與檔案管理員整合)、[結束代碼](docs/user-guide.zh-TW.adoc#scripting)與[工作檔](docs/user-guide.zh-TW.adoc#jobs)。
- **開發人員：** [從原始碼建置](#開發)、[開發指南](docs/development.zh-TW.md)與[參與貢獻](#參與貢獻)。

## 目錄

- [為什麼選擇 OxideMerge](#為什麼選擇-oxidemerge)
- [安裝](#安裝)
- [快速入門](#快速入門)
- [功能](#功能)
- [螢幕截圖](#螢幕截圖)
- [命令列](#命令列)
- [Git 與檔案管理員整合](#git-與檔案管理員整合)
- [設定](#設定)
- [已知限制](#已知限制)
- [說明文件與求助](#說明文件與求助)
- [開發](#開發)
- [參與貢獻](#參與貢獻)
- [安全性](#安全性)
- [授權條款](#授權條款)

## 為什麼選擇 OxideMerge

適合下列需求：

- **確定衝突真的已經解決。** 三方合併只有在沒有未解決的衝突，也沒有殘留的衝突標記時，才算「已完成」，此時才會告知 Git 檔案已解決；在那之前都是草稿。請參閱[草稿與已完成的合併](docs/user-guide.zh-TW.adoc#safe-merge) *（0.9.13）*。
- **變更整個資料夾而沒有意外。** 同步與資料夾合併會先顯示計畫，變更每個檔案前再檢查一次；若失敗或由您停止，則會嘗試復原已完成的變更。請參閱[同步兩個資料夾](docs/user-guide.zh-TW.adoc#folder-sync)。
- **看見變更，而不是排版。** JSON、XML、TOML 與 YAML 檔案依結構比較，重新排列的鍵與新的縮排不會掩蓋唯一變更的值。請參閱[語意比較](docs/user-guide.zh-TW.adoc#semantic)。
- **不只比較文字。** Office 文件、PDF、筆記本、影像、壓縮檔、網頁與 ELF 程式都能直接開啟，不需要其他軟體。請參閱[支援的格式](docs/supported-formats.zh-TW.md)。
- **審閱一個版本，而不只是一份差異。** 為每個檔案與變更記錄決定、比較兩個版本，並找出變更可能影響的程式碼。請參閱[審閱工作區](docs/user-guide.zh-TW.adoc#review-workspace)。
- **以指令碼重複執行。** 命令列與工作檔可在不開啟視窗的情況下，執行相同的比較、報告與同步。請參閱[命令列](docs/user-guide.zh-TW.adoc#command-line)。

依據各產品的文件，與 WinMerge、Meld、Beyond Compare 及 Araxis Merge 的對照，請參閱[功能比較](docs/OxideMerge_Feature_Comparison.zh-TW.md)。

## 安裝

請從[最新版本](https://github.com/kuopinghsu/OxideMerge/releases/latest)下載適合您系統的套件：

- **Windows 10 或 11，x64 或 Arm64：** 解壓縮 `windows-x64.zip` 或 `windows-arm64.zip`，再執行 `oxidemerge.exe`。請將
  `oxidemerge.com` 與它放在一起 *(0.9.13)*：輸入 `oxidemerge` 時，PowerShell 與 `cmd` 會使用它。
- **macOS 11 或更新版本，Apple 晶片或 Intel：** 開啟 `macos-universal.dmg`，將 **OxideMerge** 拖曳到「**應用程式**」。macOS 第一次可能會阻擋此應用程式，因為它採用臨時簽署，且未經 Apple 公證。請先嘗試開啟一次，再到「**系統設定 → 隱私權與安全性**」中選擇「**強制打開**」。請參閱 [macOS 簽署](docs/macos-signing.md)（英文）。
- **使用 X11 或 Wayland 的 Linux，x64 或 Arm64：** 對 `.AppImage` 執行 `chmod +x` 再啟動它，或解壓縮 `.tar.gz`。AppImage 可在 Ubuntu 20.04、RHEL 8、Debian 10 及更新版本上執行。

若要檢查下載的檔案，請使用該版本的 `SHA256SUMS` 檔案。

使用者指南說明各系統的細節，例如[檢查下載、更新 AppImage，以及 Linux 需要的字型](docs/user-guide.zh-TW.adoc#installation)，以及[程式無法啟動](docs/user-guide.zh-TW.adoc#ts-install)時的處理方式。

## 快速入門

先用內建範例試試看。範例是暫存複本，可以隨意變更：

1. 啟動 OxideMerge，在起始頁選擇「**試用範例**」。兩個小資料夾會並排開啟，並標示有差異的檔案，以及只存在於其中一側的檔案。
2. 按兩下 `README.md`，新增的文字會以醒目提示顯示。
3. 按 Alt+↓ 前往差異，再選擇「**合併 → 複製到右側**」複製該差異。

若要比較自己的檔案，請在起始頁輸入或拖放兩個檔案或資料夾，再選擇「**比較**」。

若要了解結構比較的好處，請在 POSIX shell 中執行下列命令（`oxidemerge` 須位於 `PATH` 中）：

```sh
printf 'host = "a.example"\nport = 8080\ntimeout = 30\n' > old.toml
printf 'port = 8_080\nhost = "a.example"\ntimeout = 60\n' > new.toml
oxidemerge old.toml new.toml
```

以文字比較時，移動並改寫過的 `port` 那一行也會列為差異。在窗格上方選擇「**語意**」，就只剩下變更過的
`timeout`。

接下來：

- **合併三個檔案：** 請依此順序開啟：**您的版本、基底版本、另一個版本**。「**合併 → 自動合併**」會套用所有不衝突的變更；解決其餘衝突後，選擇「**完成合併**」。請參閱[三方合併](docs/user-guide.zh-TW.adoc#three-way-merge)。
- **合併三個資料夾：** 「**合併 → 自動合併資料夾...**」會在您確認計畫後寫入中間的資料夾。請參閱[合併資料夾](docs/user-guide.zh-TW.adoc#folder-merge)。
- **同步兩個資料夾：** 先連同子資料夾一起比較，再選擇「**合併 → 同步資料夾...**」。鏡像會刪除只存在於目的地的項目。請參閱[同步兩個資料夾](docs/user-guide.zh-TW.adoc#folder-sync)。

## 功能

### 查看變更內容

- **檔案：** 以並排或單欄方式檢視，標示變更的文字與移動的區塊，並提供語法色彩、搜尋與書籤。各列可以緊密或對齊排列，也可用[同步點](docs/user-guide.zh-TW.adoc#sync-points)修正錯誤的對應。請參閱[比較文字檔](docs/user-guide.zh-TW.adoc#text-comparison)。
- **資料夾：** 可包含子資料夾，並依[名稱篩選](docs/user-guide.zh-TW.adoc#filters)；以「[所有差異](docs/user-guide.zh-TW.adoc#all-differences)」在同一份清單中檢視所有變更過的文字檔；預覽會[接著前往下一個有變更的檔案](docs/user-guide.zh-TW.adoc#folder-navigation)；「**變更統計**」欄顯示每個檔案的變更比例 *（0.9.13）*。「**配對選取的檔案**」可比較兩個名稱不同的檔案。請參閱[比較資料夾](docs/user-guide.zh-TW.adoc#folder-comparison)。
- **總覽** *（0.9.13）*：[大綱](docs/user-guide.zh-TW.adoc#outline)將每個差異列在所屬的標題、索引鍵或資料夾之下，「**變更檢查器**」則說明所選差異為何計入。
- **非常大的檔案** *（0.9.13）*：數 GB 的記錄檔與磁碟映像會以唯讀方式[分段比較](docs/user-guide.zh-TW.adoc#large-files)，只需少量記憶體。
- **只看重要的差異：** 可忽略空白、大小寫、換行字元、註解或符合模式的行，並容許數字的誤差。將這些選擇存成[規則檔](docs/user-guide.zh-TW.adoc#compare-rules)即可與他人共用。
- **修訂版本：** 將檔案或資料夾與
  [Git、Subversion 或 Mercurial 修訂版本](docs/user-guide.zh-TW.adoc#git-revision)比較，或互相比較[兩個修訂版本](docs/user-guide.zh-TW.adoc#two-revisions)，後者也支援 Perforce *（0.9.13）*。
- **伺服器與壓縮檔：** 透過 [SFTP 與 FTP](docs/user-guide.zh-TW.adoc#remote-sftp) 比較，並將 ZIP、TAR、7z 與 RAR
  [壓縮檔](docs/user-guide.zh-TW.adoc#archives)當作資料夾開啟。儲存時會將變更寫回，但 RAR 壓縮檔為唯讀。
- **剪貼簿：** 「**比較剪貼簿**」完全不需要檔案。

### 合併而不遺失成果

- **複製、輸入與復原：** 在兩側之間複製變更，以一個或[多個游標](docs/user-guide.zh-TW.adoc#multiple-cursors)編輯文字，並可復原任何步驟。另有選項可為每個覆寫的檔案保留 `.bak` 複本。
- **三方合併：** 一個步驟就能套用所有不衝突的變更，合併列會顯示剩餘的衝突數。[含有衝突標記的檔案](docs/user-guide.zh-TW.adoc#conflict-files)也會在同一個檢視中開啟。
- **草稿與已完成的合併** *（0.9.13）*：儲存按鈕會顯示「**儲存草稿**」或「**完成合併**」，讓您隨時知道儲存的是哪一種，且結果與基底檔案分開儲存。「**驗證**」會檢查尚未儲存的結果，「**匯出合併證據...**」則將檢查內容寫入檔案。
- **合併驗證**會將已儲存的結果與規劃的合併比較。它檢查的是位元組而非意義，無法證明合併是正確的。請參閱[合併驗證](docs/user-guide.zh-TW.adoc#merge-verification)。
- **復原：** 未儲存的文字可在[當機後還原](docs/user-guide.zh-TW.adoc#recovery)；[操作紀錄](docs/user-guide.zh-TW.adoc#operation-history)可復原中斷的同步，或中斷的資料夾合併 *（0.9.13）*。

### 讓兩個資料夾保持一致

- **鏡像、更新或雙向：** 讓一個資料夾與另一個一致、只更新它，或依共同基準資料夾判斷並採用兩側的變更。
- **先預覽：** 計畫會說明每個項目將如何處理及其原因，大量刪除會再次詢問。鏡像時，若新舊位置在同一個磁碟，重新命名的檔案會直接移動，而不會重新複製。
- **保護變更：** 絕不覆寫預覽後又編輯過的檔案。若套用失敗或由您停止，OxideMerge 會嘗試復原已完成的變更；若無法全部復原，則會保留復原用的複本並列出檔案。

### 深入結構化資料與文件

- **JSON、XML、TOML 與 YAML：** 「**語意**」檢視依路徑比較值，並可[合併不衝突的變更](docs/user-guide.zh-TW.adoc#semantic)；[樹狀檢視](docs/user-guide.zh-TW.adoc#tree)將兩個檔案顯示為一棵對齊的樹，並可依路徑搜尋。[語意設定檔](docs/user-guide.zh-TW.adoc#semantic-profiles)說明哪些內容不計入，[JSON Schema](docs/user-guide.zh-TW.adoc#schema-check) 則說明允許的內容 *（0.9.13）*。
- **CSV 與 TSV 表格：** 比較與編輯儲存格、依[鍵欄](docs/user-guide.zh-TW.adoc#table-keys)對應各列，並將相近的數字視為相等。每一欄可以有[各自的容許誤差、單位與日期格式](docs/user-guide.zh-TW.adoc#table-profiles) *（0.9.13）*。
- **Word、Excel、PowerPoint、OpenDocument、RTF 與 PDF 檔案：** 以唯讀方式比較其中的文字與表格。Word、Excel、PowerPoint 與
  PDF 檔案另有[格式化檢視](docs/user-guide.zh-TW.adoc#documents-formatted)，會顯示標題、清單與圖片。不比較頁面版面。
- **筆記本與程式：** 逐一比較 Jupyter 筆記本的儲存格（不含輸出），並依標頭、區段與符號比較 ELF 程式。
- **[韌體](docs/user-guide.zh-TW.adoc#firmware-comparison)** *（0.9.13）*：在命令列依位址比較 Intel HEX、S-record 與原始映像檔，依區段與符號比較 ELF、PE 與 Mach-O 程式，以及比較連結器對應檔。
- **影像、二進位檔與網頁：** 以重疊、滑動、閃爍或差異方式比較[影像](docs/user-guide.zh-TW.adoc#image-comparison)，並可對齊移動的列 *（0.9.13）*；[位元組](docs/user-guide.zh-TW.adoc#binary-comparison)可以編輯，並標示移動的區塊；比較[網頁](docs/user-guide.zh-TW.adoc#web-comparison)不需要瀏覽器。

各檔案類型比較哪些內容、哪些可以編輯與儲存及其限制，請參閱[支援的格式](docs/supported-formats.zh-TW.md)。

### 審閱與分享變更

- **報告：** HTML、PDF 與 XML [報告](docs/user-guide.zh-TW.adoc#reports)、HTML 投影片、CSV 與文字摘要，以及列印。也可以建立與套用修補檔。
- **審閱工作區：** 為每個檔案與變更記錄決定、註解與標籤，並存成一個檔案，以便在其他地方繼續。檔案變更後，先前的決定會標示為過期。
- **[版本摘要](docs/user-guide.zh-TW.adoc#baselines)：** 將兩個資料夾、修訂版本或已儲存的審閱當作版本比較，並另外列出移動與重新命名的檔案。
- **[原則檢查](docs/user-guide.zh-TW.adoc#policies)** *（0.9.13）*：以一個檔案說明版本必須符合的條件，由建置伺服器或您自己檢查，並提供報告與結束代碼。
- **[潛在影響](docs/user-guide.zh-TW.adoc#impact)：** 找出提到變更內容的程式碼及其原始碼行。這是供您查看的位置清單，並不證明程式的行為。
- **稍後再繼續：** 儲存[專案](docs/user-guide.zh-TW.adoc#projects)、附有註記的比較、資料夾審閱與[具名工作區](docs/user-guide.zh-TW.adoc#workspaces)，或複製某個變更的位置來分享。

這些工具的確切規則與限制，請參閱[分析指南](docs/analysis-guide.md)（英文）。

### 依您的習慣調整

- **外觀：** 淺色與深色佈景主題、高對比、色盲友善色彩、減少動態效果、緊湊配置，以及[佈景主題編輯器](docs/user-guide.zh-TW.adoc#theme-editor)。[`assets/themes`](assets/themes) 中有 26 個現成的佈景主題檔。
- **語言：** 英文、繁體中文、簡體中文、日文、韓文、德文、法文、西班牙文、俄文、巴西葡萄牙文與義大利文，或[您自行新增的語言](docs/user-guide.zh-TW.adoc#adding-language)。翻譯由機器輔助完成。
- **操作方式：** 水平或垂直分頁，以及命令搜尋（macOS 為 ⌘K，Windows 與 Linux 為 Ctrl+K）。
- **換一台電腦：** 以一個檔案[移轉您的設定](docs/user-guide.zh-TW.adoc#settings-transfer) *（0.9.13）*。

## 螢幕截圖

**三方合併**

![三方合併與合併列](images/three.png)

**資料夾比較**

![資料夾比較](images/folder.png)

更多畫面：[起始頁](images/start.png)、[文字比較](images/text.png)與[格式化模式中的網頁](images/web.png)。[使用者指南](docs/user-guide.zh-TW.adoc)有各個檢視的畫面。

<a id="指令列"></a>

## 命令列

下列範例假設 `oxidemerge` 位於 `PATH` 中。在 macOS 上，程式通常位於
`/Applications/OxideMerge.app/Contents/MacOS/oxidemerge`。

```sh
# 比較兩個檔案，或兩個資料夾及其子資料夾
oxidemerge old.txt new.txt
oxidemerge -r old-folder new-folder

# 將資料夾與它的某個修訂版本比較
oxidemerge --rev HEAD~1 src

# 合併三個檔案，並將中間窗格儲存到另一個檔案
oxidemerge mine.txt base.txt theirs.txt -o merged.txt

# 不開啟視窗：列出差異，或寫入報告
oxidemerge --cli old.txt new.txt
oxidemerge -r old-folder new-folder --report report.html --report-diffs
```

`--cli`、`--report` 與 `--patch` 會在不開啟視窗的情況下比較，並以下列代碼結束：

| 代碼 | 意義 |
| --- | --- |
| `0` | 內容相同。 |
| `1` | 內容不同。 |
| `2` | 發生錯誤。 |

由版本控制系統啟動，或使用 `-o` 的三方合併，只有在結果已完成時才會以 `0` 結束 *（0.9.13）*。分析與同步命令有各自的代碼。

工作檔可依序執行多個比較、報告與同步：

```json
{
  "version": 1,
  "jobs": [
    { "name": "report", "left": "a", "right": "b", "recursive": true, "report": "report.html" },
    { "kind": "sync", "source": "a", "destination": "${env:BACKUP}", "mode": "mirror", "apply": true }
  ]
}
```

```sh
oxidemerge --job nightly.oxjob --dry-run  # 列出每個工作會讀取與寫入的內容
oxidemerge --job nightly.oxjob --yes      # 執行工作；同步需要 --yes
```

使用者指南另有：

- [所有選項](docs/user-guide.zh-TW.adoc#command-line)，也可用 `oxidemerge --help` 顯示。
- [結束代碼，以及持續整合用的指令碼](docs/user-guide.zh-TW.adoc#scripting)。
- [工作檔](docs/user-guide.zh-TW.adoc#jobs)，以及如何[在程式中執行](docs/user-guide.zh-TW.adoc#jobs-in-the-program)。
- 使用 `--sync-plan` 與 `--sync-apply`，[依檢查過的計畫同步](docs/user-guide.zh-TW.adoc#folder-sync)。
- [分析報告](docs/user-guide.zh-TW.adoc#analysis-command-line)：以 JSON、HTML 或 XML 輸出合併檢查、語意比較、版本摘要與潛在影響。

## Git 與檔案管理員整合

### Git

若要將 OxideMerge 設為 Git 的圖形化比較與合併工具，請將 `oxidemerge` 加入 `PATH`，或使用完整路徑，並在 Bash 或
Git Bash 等 POSIX shell 中執行下列命令：

```sh
git config --global diff.tool oxidemerge
git config --global difftool.oxidemerge.cmd 'oxidemerge "$LOCAL" "$REMOTE"'
git config --global merge.tool oxidemerge
git config --global mergetool.oxidemerge.cmd \
  'oxidemerge "$LOCAL" "$BASE" "$REMOTE" -o "$MERGED" --dl Local --dr Remote --wl --wr'
git config --global mergetool.oxidemerge.trustExitCode true
```

之後 `git difftool` 會逐一比較檔案，`git difftool --dir-diff` 會比較資料夾，`git mergetool` 則用來解決衝突：沒有剩餘衝突後，選擇「**完成合併**」。

> [!IMPORTANT]
> 本說明的舊版使用 `trustExitCode false`，Git 會因此將仍有衝突的已儲存**草稿**視為已解決：請改為 `true`。
> OxideMerge 0.9.12 及更早版本在 Git 啟動的合併結束時一律以 `0` 結束，因此使用這些版本時，提交前請先檢查檔案，即使您未儲存就關閉視窗也一樣。請參閱使用者指南的 [Git](docs/user-guide.zh-TW.adoc#git)。

### Subversion、Mercurial 與 Perforce

`svn diff --diff-cmd oxidemerge` 可以直接使用。使用 Subversion 合併，以及使用 Mercurial、Perforce 與 P4V 比較及合併，須在各系統自己的設定中設定，請參閱
[Subversion、Mercurial 與 Perforce](docs/user-guide.zh-TW.adoc#other-vcs)。P4V 不會讀取結束代碼，因此請等合併列顯示「已完成」後，再於 P4V 選擇 *Accept Merged*。

### 檔案管理員

使用「**工具**」選單，或執行 `oxidemerge --register-shell`，即可從 Windows 檔案總管、macOS Finder、Nautilus、Nemo 或
Dolphin 進行比較。在 Windows 11 上，這些命令位於「**顯示其他選項**」中。移動程式後，請重新註冊。請參閱[檔案管理員](docs/user-guide.zh-TW.adoc#file-manager)。

## 設定

「**選項**」包含比較設定、外觀與語言，儲存在下列檔案：

- **Windows：** `%APPDATA%\OxideMerge\config.json`
- **macOS：** `~/Library/Application Support/OxideMerge/config.json`
- **Linux：** `~/.config/OxideMerge/config.json`

您可以變更設定的儲存位置，以及資料夾比較顯示的內容：

- **可攜式使用：** 在程式旁建立空白的 `oxidemerge.json` 檔案，OxideMerge 就會將設定儲存在該處，但復原日誌與匯出的佈景主題除外。請參閱[可攜式與獨立設定](docs/user-guide.zh-TW.adoc#portable-configuration)。
- **獨立設定：** 將 `OXIDEMERGE_CONFIG_DIR` 環境變數設為另一個資料夾。
- **篩選器：** `*.rs;*.toml;!target/` 會顯示 Rust 與 TOML 檔案，並隱藏 `target` 資料夾。也可以使用 WinMerge 的
  `.flt` 檔案。請參閱[篩選器](docs/user-guide.zh-TW.adoc#filters)。

## 已知限制

依賴 OxideMerge 處理下列工作前，請先了解這些限制。使用者指南有[完整清單](docs/user-guide.zh-TW.adoc#limitations)，各檔案類型的限制則列於[支援的格式](docs/supported-formats.zh-TW.md)。

- **資料夾變更並非一次全部生效。** 同步與資料夾合併會逐一變更檔案，因此其他程式可能會看到部分檔案已變更的狀態。它們只在您啟動時執行，不會持續監看變更。
- **文件是以讀取到的文字比較，** 而不是以頁面比較：不包含版面、字型、公式與圖表，且比較為唯讀。PDF 中多欄與表格的順序可能有誤，掃描檔須先進行光學字元辨識，`.doc`、`.xls` 與 `.ppt` 檔案則需要[您自行安裝的轉換程式](docs/user-guide.zh-TW.adoc#unpackers)。
- **網頁**比較不會執行網頁的指令碼，也不會登入。
- **文字窗格用於審閱與合併，** 並非完整的編輯器，單欄檢視也無法編輯。啟用自動格式化時，JSON 與 XML 檔案為唯讀。
- **壓縮檔：** RAR 壓縮檔與已簽署的套件為唯讀，且不支援分割成多個部分的壓縮檔。
- **版本控制：** 「與修訂版本比較」不支援 Perforce。OxideMerge 無法回應 Subversion 或 Perforce 的登入要求，請先使用 `svn` 或 `p4` 登入。
- **WinMerge** 的專案檔與篩選器檔案可以使用，但不支援它的外掛程式。
- **Linux：** AppImage 需要 glibc 2.28 或更新版本。
- **翻譯**由機器輔助完成，尚未經母語人士審閱。

## 說明文件與求助

- [使用者指南](docs/user-guide.zh-TW.adoc)（[英文](docs/user-guide.adoc)）：所有檢視與選項、鍵盤快速鍵與[疑難排解](docs/user-guide.zh-TW.adoc#troubleshooting)。
- `main` 上最新版本的 PDF 使用者指南：[繁體中文](docs/dist/oxidemerge-user-guide.zh-TW.pdf)與[英文](docs/dist/oxidemerge-user-guide.pdf)。每個發行版本也附有該版本的指南。
- [支援的格式](docs/supported-formats.zh-TW.md)：各種檔案類型的比較方式、哪些可以編輯與儲存，以及其限制。
- [分析指南](docs/analysis-guide.md)：各分析工具的規則，以及合併檢查與資料夾合併復原能保證與不能保證的事項（英文）。
- [功能比較](docs/OxideMerge_Feature_Comparison.zh-TW.md)：OxideMerge 與其他產品文件所列功能的對照。
- [效能測試](docs/benchmarks.md)：效能量測結果與量測方式（英文）。
- [變更紀錄](CHANGELOG.md)：各版本的變更內容（英文）。

在程式中按 **F1** 或按一下 **?** 按鈕，即可開啟「**說明與快速鍵**」。

## 開發

若要建置 OxideMerge，請先透過 [rustup](https://rustup.rs/) 安裝 Rust 工具鏈。Linux 另需要 C 與 C++ 編譯器，Windows 與 Linux 也需要 Perl。接著在儲存庫資料夾中執行：

```sh
cargo build --release --locked
cargo test --locked
```

建置完成的程式為 `target/release/oxidemerge`（Windows 為 `oxidemerge.exe`）。執行 `make demo` 可開啟範例資料夾比較。系統需求、Make 目標、測試與發行步驟，請參閱[開發指南](docs/development.zh-TW.md)。

## 參與貢獻

歡迎回報問題、提出功能建議、改善文件或協助翻譯。您可以在
[GitHub 問題回報頁面](https://github.com/kuopinghsu/OxideMerge/issues)提出問題，或送出合併請求。修改程式碼時，請依照[開發指南](docs/development.zh-TW.md)操作，並在送出合併請求前執行相關檢查。

## 安全性

若要回報安全性問題，請參閱 [SECURITY.md](SECURITY.md)（英文）。該文件也說明 OxideMerge 如何處理不受信任的檔案，以及如何檢查相依套件。

## 授權條款

OxideMerge 採用 [MIT 授權條款](LICENSE)發布。

發行版本也包含採用各自寬鬆授權條款的第三方程式碼，列於 [`deny.toml`](deny.toml)：`Cargo.lock` 中的 Rust 套件，以及為 SFTP 編譯進來的 C 函式庫 libssh2（BSD 3-Clause）與 OpenSSL（Apache 2.0）。

RAR 壓縮檔是以同樣編譯進來的 UnRAR 程式庫（作者 Alexander Roshal）讀取，該程式庫並非開放原始碼：依 UnRAR 授權條款（`unrar_sys` 套件中的 `vendor/unrar/license.txt`），其原始碼可免費用於任何軟體以處理 RAR 壓縮檔，但不得用來開發與 RAR（WinRAR）相容的壓縮程式，也不得用來重現屬於專有技術的 RAR
壓縮演算法。
