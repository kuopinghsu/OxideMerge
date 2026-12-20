# <img src="images/icon.png" alt="" width="40" align="top"> OxideMerge

[English](README.md) | 繁體中文

OxideMerge 是免費且開放原始碼的檔案與資料夾比較及合併工具，可在 Windows、macOS 與 Linux 上使用。
程式使用 Rust 開發，名稱取自鐵鏽的成分「氧化鐵」。您可以用它審閱變更、同步資料夾與解決合併衝突。

**看清每一處差異，掌握每一次合併。**

![Windows、macOS 與 Linux 上的 OxideMerge](images/banner.jpg)

**[下載](https://github.com/kuopinghsu/OxideMerge/releases)** ·
[使用者指南](docs/user-guide.zh-TW.adoc)（[PDF](docs/dist/oxidemerge-user-guide.zh-TW.pdf)） ·
[功能比較](docs/OxideMerge_Feature_Comparison.md)（英文） ·
[變更紀錄](CHANGELOG.md)（英文）

本說明與使用者指南描述的是 `main` 分支。[變更紀錄](CHANGELOG.md)中列於 **0.9.13（Unreleased，尚未發行）**
的內容，例如草稿與已完成的合併、比較兩個修訂版本、移轉設定，以及復原中斷的資料夾合併，尚未包含在 0.9.12
的下載版本中。

![OxideMerge 起始頁](images/start.png)

## 目錄

- [主要功能](#主要功能)
- [螢幕截圖](#螢幕截圖)
- [安裝](#安裝)
- [快速入門](#快速入門)
- [命令列](#命令列)
- [Git 與檔案管理員整合](#git-與檔案管理員整合)
- [設定](#設定)
- [說明文件與求助](#說明文件與求助)
- [已知限制](#已知限制)
- [開發](#開發)
- [參與貢獻](#參與貢獻)
- [安全性](#安全性)
- [授權條款](#授權條款)

## 主要功能

### 檔案與資料夾

- 比較兩個檔案或資料夾，也可以加入兩者共同的原始版本，進行三方比較。
- 比較資料夾及其子資料夾、依名稱篩選項目，並在兩個資料夾之間複製項目。
- 比較兩個本機資料夾時，各選一個只存在於左側和右側的檔案，再選擇「**配對選取的檔案**」即可比較。儲存專案後即可保留配對。
- 在資料夾比較中，透過可排序的「**變更統計**」欄查看內容變更比例及資料夾整體內容變更比例。每個數值都記錄測量時的比較方式、選項、檔案與數值來源；XML 報告也會列出。
- 透過「**所有差異**」，在同一份清單中檢視資料夾比較裡所有變更過的文字檔。
- 「**下一個差異**」與「**上一個差異**」會逐一走過資料夾清單下方顯示的檔案（文字、二進位或影像的唯讀預覽），
  再接著前往下一個有變更的檔案。狀態列會顯示目前位置，例如「檔案 2 / 5 · 差異 3 / 7」。在三方資料夾比較中，
  「**下一個衝突**」與「**上一個衝突**」會接著前往下一個兩側都有變更、且仍有未解決衝突的檔案。
- **同步兩個資料夾：** 先預覽如何讓一個資料夾與另一個一致，或只以另一個更新它，經您確認後才套用變更。若套用失敗或您停止套用，OxideMerge 會嘗試復原已完成的變更；
  若未能全部復原，會保留日誌並列出需要處理的檔案。
  同步兩個本機資料夾時，可選擇「**雙向同步**」，以獨立的共同基準資料夾判斷兩側各自的變更。
- 將 ZIP、TAR、7z、RAR 等支援的壓縮檔當作資料夾開啟，包括受密碼保護的 ZIP、7z 與 RAR，以及以各種常見方式壓縮的 ZIP 項目。
  可編輯、複製、合併或刪除其中的檔案，儲存後會將變更寫回壓縮檔，並以相同密碼維持加密；壓縮較慢的 `.tar.xz` 或 7z 會在背景寫入。
  RAR 壓縮檔為唯讀。
- 將檔案或資料夾與 Git、Subversion 或 Mercurial 的修訂版本比較。
- **比較兩個修訂版本**（「**檔案 → 其他比較 → 比較兩個修訂版本...**」，或起始頁的「**比較修訂版本**」）：
  可在 Git、Subversion、Mercurial 與 Perforce 中比較兩個修訂版本，例如兩個標籤、分支或提交（Subversion
  為同一路徑的兩個修訂版本）；某個提交與其父提交（Git 與 Mercurial）；或某分支自分岔後的變更（Git）。
  兩側都是唯讀副本；「**僅限變更的檔案**」只保留不同的檔案。請參閱
  [比較兩個修訂版本](docs/user-guide.zh-TW.adoc#two-revisions)。
- **透過 SFTP 與 FTP 比較：** 從伺服器下載檔案或資料夾，與本機路徑或另一個遠端位置比較。
  遠端路徑可直接輸入，或從伺服器的檔案清單中選擇。您可以用密碼、私密金鑰或 SSH 代理程式登入。
  「儲存」會上傳變更並刪除已移除的項目，寫入前會檢查，避免覆寫伺服器上已變更的檔案；
  「從伺服器重新載入」會再次下載。未知的主機金鑰或自我簽署憑證會先顯示供您確認，再送出登入資料。
  密碼與金鑰密碼只會保留在記憶體中，直到分頁關閉。
  SFTP 支援 `~/.ssh/config`、跳板主機、登入提問與主機憑證。此外，也支援代理伺服器、FTP 主動模式與
  FTPS 用戶端憑證。命令列與工作檔可使用 `sftp://`、`ftp://`、`ftpes://` 或 `ftps://` 路徑，
  密碼取自 `OXIDEMERGE_REMOTE_PASSWORD`。詳情請參閱[遠端比較指南](docs/user-guide.zh-TW.adoc#remote-sftp)。

### 文字

- 以並排或單欄方式檢視差異，並標示變更的字詞與移動過的區塊。
- 將變更從一側複製到另一側、編輯文字，並復原或重做編輯。
  按住 Ctrl 點按（macOS 按 ⌘ 點按）可新增文字游標，同時在多處編輯。
- 在三方比較中，一次合併所有不衝突的變更；合併列會顯示剩餘的衝突數。
- **草稿與已完成的合併：** 仍有衝突時，儲存按鈕顯示「**儲存草稿**」；沒有衝突時則顯示「**完成合併**」。
  只有在儲存時沒有未解決的衝突、沒有衝突標記，且結果不會取代的輸入檔都未變更（JSON、TOML、YAML 或 XML
  還須能夠解析），結果才算已完成；也只有已完成的結果會讓 Git、Subversion、Mercurial 或 `p4 resolve`
  將衝突視為已解決（P4V 不讀取結束代碼）。「**驗證**」會檢查
  尚未儲存的結果，「**匯出合併證據...**」會寫出 JSON 報告。請參閱
  [草稿與已完成的合併](docs/user-guide.zh-TW.adoc#safe-merge)。
- 開啟 Git 或其他版本控制系統產生的衝突標記檔案，並以並排方式解決衝突。
- **比較剪貼簿：** 「**檔案 → 其他比較 → 比較剪貼簿**」會開啟一個文字比較，左側是剪貼簿的文字，右側是空白且可編輯的窗格——貼上第二份文字即可比較兩者，不需要任何檔案。
- 忽略空白字元、註解或符合特定模式的行。已儲存的比較規則與數值容許誤差，適合用來比較自動產生的檔案與量測資料。
- 提供語法醒目提示、尋找與取代及書籤功能。在並排檢視中，選取的文字或文字游標所在的單字，
  會在各個出現處醒目標示；「**尋找**」會以選取的文字作為搜尋文字。
- **CSV 與 TSV 檔案：** 以表格比較記錄，支援含有換行的記錄。
  您可以編輯儲存格，或在兩側之間複製儲存格的值。CSV 檔案的分隔符號（逗號、分號、定位字元或 `|`，
  或 Excel 的 `sep=` 行）會從前幾行自動判斷，且兩側各自保留自己的分隔符號，因此 TSV
  也能與 CSV 比較。列可以依鍵欄配對而非依位置，欄可以依標題名稱配對，差距在設定的容許誤差內的數字視為相同。配對後的列可依左側、右側或鍵值順序列出。
  大型表格會在背景配對，顯示進度並可「**取消**」，報告也會記錄列的配對方式。
- 加入同步點，讓比較時配錯的行重新對齊。
- 可在「**檢視 → 排列方式**」或「**選項 → 一般**」選擇排列方式：
  - 「**緊密排列**」（預設）：文字之間不留空白。
  - 「**對齊排列**」：在新增與刪除的行對面留白，讓對應的行保持並排。

### 其他檔案類型

- **二進位檔：** 以並排的十六進位檢視查看變更的位元組。按一下位元組即可修改：輸入十六進位數字或文字、插入或刪除位元組，然後儲存。
  **移動區塊**會標示位於不同位移的相同位元組，包括因插入或刪除而移位的區塊。選取已標示的位元組後，按**前往相符區塊**即可跳到對應位置。編輯後會在背景重新偵測。
- **影像：** 並排比較影像，或使用疊合、滑動分隔線、閃爍與差異檢視。
  「**對齊移動的列**」會逐列比較兩張寬度相同的影像，因此只是上下移動的內容（例如工具列高度改變後，
  其下方的所有內容）不會被標示為差異。
- **文件、試算表與程式：** 比較 PDF、Word（`.docx`、`.docm`、`.dotx`、`.dotm`）、
  PowerPoint（`.pptx`、`.pptm`、`.potx`）、OpenDocument 文件（`.odt`）、RTF（`.rtf`）、
  Excel（`.xlsx`、`.xlsm`、`.xltx`、`.xltm`）與 OpenDocument 試算表（`.ods`）中的文字。
  ELF 程式、共用程式庫與目的檔則依標頭、區段與符號比較。不需另外安裝程式，這類比較均為唯讀。
  活頁簿以「**表格**」檢視開啟，每個工作表各有一個索引標籤。若要在含多個工作表的活頁簿中依鍵值配對，請在工作表索引標籤列選擇「**依鍵值比較此工作表**」。
  Excel 合併儲存格會顯示其範圍，差異則依儲存格的值判定。
- **Jupyter 筆記本（`.ipynb`）：** 逐一儲存格比較，每個儲存格標示為程式碼儲存格、Markdown 儲存格或原始儲存格，只比較該儲存格本身的內容；
  執行後的輸出、執行次數等中繼資料都不會列入，因此未變更內容而重新執行的筆記本 會視為相同。
- **格式化文件：** Word、PowerPoint 與 PDF 比較預設以「**格式化**」檢視開啟；活頁簿預設為「**表格**」，
  Excel 活頁簿也可在窗格上方選擇「**格式化**」。兩側會並排顯示標題、粗體與斜體文字、清單、連結與表格。
  簡報會以每張投影片一個標題顯示，並附上段落與圖片。表格會顯示合併儲存格，活頁簿的值則依日期、金額與百分比格式顯示。圖片會附上描述與內容指紋，
  方便辨識圖片變更。有結構標籤的 PDF 會依標籤顯示；沒有標籤但能選取文字的 PDF，則推斷標題與段落。
- **網頁：** 預設會將兩個網頁轉換為 Markdown，並排顯示格式化的內容，同時醒目提示變更的區塊與字詞，並在各區塊下方顯示其中的圖片。
  網頁旁的圖片與連結會以相對於網頁的位址比較，因此位於不同資料夾的兩份網站副本也能對齊。本機網頁不會為了圖片連線到任何網頁伺服器。其他模式可顯示可見文字（圖片以替代文字顯示）、HTML 原始碼或下載的資源。
  所有模式都不需要網頁瀏覽器。本機的 `.html`
  檔案也會以網頁方式開啟。

### 報告與儲存成果

- 匯出可離線使用的單一 HTML 報告（搜尋、依類型篩選、淺色／深色主題、鍵盤導覽，以及可選的審閱進度）、
  每張投影片顯示一個差異的 HTML 投影片，以及供其他程式讀取的 XML 報告。資料夾比較摘要可匯出為 CSV 或純文字。
- 匯出與列印 PDF 報告：內嵌字型，中文、日文與韓文也能正確列印；以黑白列印時，標記仍清楚可辨。
- 產生修補檔。套用統一格式的修補檔時，可先檢查結果再儲存。
- 將比較設定儲存為專案檔；將文字比較連同書籤與註記一起儲存；
  或將檔案內容、設定、書籤與註解一起儲存為可攜式資料夾審閱。
- **工作區：** 「**檔案 → 工作區 → 另存為工作區...**」會將目前開啟、能從檔案重新開啟的分頁以您指定的名稱儲存於設定中，直到您刪除為止。
  「**檔案 → 工作區**」會列出已儲存的工作區（前 15 個；「**管理工作區…**」會列出全部），選擇後即可一次重新開啟
  該工作區的所有分頁，與目前已開啟的分頁並存。
- **當機復原：** 開啟「保留未儲存的工作以便復原」後，OxideMerge 可在當機後還原未儲存的文字。
  「工具 → 操作紀錄...」可在程式已開啟時列出遺留快照、未完成的資料夾同步與未完成的自動資料夾合併，
  並可復原後兩者。它列出的是磁碟上仍保留的復原資料，而不是每項已完成的操作。請參閱
  [操作紀錄](docs/user-guide.zh-TW.adoc#operation-history)。
- **移轉設定：** 「檔案 → 移轉設定 → 匯出設定…」會將偏好設定、比較規則、篩選器、佈景主題與語言套件寫入
  單一 `.oxsettings` 檔案；最近的比較、伺服器與工作區可選擇是否包含。「匯入設定…」會先備份目前的設定，
  並顯示備份位置。請參閱[移轉設定](docs/user-guide.zh-TW.adoc#settings-transfer)。
- **可分享的變更位置：** 「編輯 → 複製變更位置」會複製 `oxidemerge:v1:…` URI；「跳至」可在對應比較中開啟。

### 審閱與分析

分析只會在您開啟時執行，不會寫入原始檔案。在語意檢視中，複製命令會修改窗格中的文字，
儲存後才會寫入檔案。

- **合併驗證：** 在三方文字或資料夾比較中，開啟側邊抽屜的「合併驗證」分頁。先在記憶體中預覽合併結果，
  再依預覽檢查已儲存的結果：檔案檢查其位元組，資料夾則檢查計畫中的每項複製、合併與刪除。
- **語意比較：** 「**文字／語意**」會依結構比較 JSON、XML、TOML 與 YAML 檔案。JSON、TOML 與 YAML
  的數字依數值比較，因此 `1` 與 `1.0` 視為相同。變更以路徑樹狀圖顯示，並標示移動過的陣列項目；您也可以指定用來配對陣列項目的鍵。
  可將單一值複製到另一側而不影響檔案的其餘部分，或比較三個檔案，並為每個衝突採用左側或右側的值。「**預覽無衝突合併**」會顯示可一併套用的變更數量，「**合併無衝突變更**」則會將它們套用到中間窗格，可用一次復原撤銷；衝突、無法明確配對的項目、移動、依位置配對的陣列中的插入與移除，以及已在中間窗格編輯過的值，則留給您處理。資料夾選項可將結構相同的檔案視為相同。
- **樹狀檢視：** 「**樹狀**」將兩個 JSON、YAML、TOML 或 XML 檔案顯示為一棵對齊的樹，對應的節點位於同一列，只存在於一側的節點以占位列表示。
  物件成員與屬性不論順序或寫法都位於同一列，插入的陣列元素或 XML 元素只算一項新增，未變更的子樹或依鍵配對的項目改變位置時則為移動。收合節點內的變更會計數，上一個／下一個差異不會略過；選取節點的原始碼與「顯示原始碼」可回到文字檢視。
  物件陣列依每個元素都有、且值各不相同的 `id`、`name` 或 `key` 成員配對，`servers@name` 或 `book@id` 等索引鍵規則可配對其他重複項目。
  可用 `$.server.port` 或 XPath 子集搜尋，「以集合檢視」將重複項目列成表格。
- **審閱工作區：** 在資料夾比較中，為每個檔案與每項變更記錄決定，加上註解、理由與標籤，並跳到下一個尚未審閱的項目。將審閱儲存為 `.oxmreview` 檔後，可在其他電腦上繼續。
  檔案有變更時，先前的決定會標示為過期；變更過的區塊絕不會自動接受。
- **版本摘要：** 將兩個資料夾、Git 修訂版本或已儲存的審閱當作兩個版本比較。移動與重新命名的檔案，會與新增、刪除的檔案分開列出。
- **潛在影響：** 找出可能受到變更影響的程式碼，並附上原始碼行作為依據：
  - 匯入變更檔案的位置，以及在依名稱匯入已變更函式與型別的檔案中使用它們的位置（標示為「確切」）；
  - 提到已變更路徑、名稱或設定鍵的位置（標示為「啟發式」）。

  這些結果無法證明程式執行時的行為，也不代表建置或測試能夠通過。

各工具的規則與限制，請參閱[分析指南](docs/analysis-guide.md)（英文）。

### 介面與整合

- 提供淺色與深色主題，以及高對比、減少動態效果與緊湊版面等設定。
- **分頁配置：** 比較上方的水平分頁，或左側可調整寬度的垂直分頁清單。可在「檢視 → 分頁配置」或「選項 → 一般」中選擇。
- 主題編輯器：變更淺色與深色主題的介面、差異與語法顏色、即時預覽，並將淺色與深色外觀一起匯出或匯入到同一個 JSON 主題檔，並提供給編輯器使用的 [JSON Schema](docs/theme.schema.json)。編輯器內建兩個色盲友善主題，以及八個風格各異的主題（Breeze、Catppuccin Mocha、Dracula、Eldritch Cthulhu、GitHub、Paper、Solarized、Tokyo Night），也會列出設定資料夾 `themes` 中的主題檔，按一下即可載入。[`assets/themes`](assets/themes) 中有 26 個同時包含淺色與深色的現成主題，包括熱門編輯器主題、兩個色盲友善主題，以及由 SourceGit 與 KDE Plasma 轉換而來的主題。也可以匯入 SourceGit 主題，並在 KDE Plasma 上讓顏色跟隨 Plasma 色彩配置。
- 命令搜尋：在 macOS 按 ⌘K，在 Windows 與 Linux 按 Ctrl+K。
- 內建 11 種語言：英文、繁體中文、簡體中文、日文、韓文、德文、法文、西班牙文、俄文、巴西葡萄牙文與義大利文。您也可以透過語言檔加入其他語言。
- 可搭配 Git 使用，也可以從命令列或檔案管理員啟動比較。

## 螢幕截圖

**資料夾比較**

![資料夾比較](images/folder.png)

**文字比較**

![文字比較](images/text.png)

**三方合併**

![使用合併列的三方合併](images/three.png)

**以格式化模式比較網頁**

![以格式化模式比較兩個網頁](images/web.png)

## 安裝

請從 [GitHub 發行頁面](https://github.com/kuopinghsu/OxideMerge/releases)下載適合您系統的套件。每個發行版本也附有英文與繁體中文 PDF 使用者指南。
發行頁面會列出每個檔案的
SHA-256 檢查碼，`SHA256SUMS` 檔案則列出全部的檢查碼，方便您驗證下載的檔案：在同時放有兩者的資料夾中，macOS 請執行 `shasum -a 256 -c --ignore-missing SHA256SUMS`，Linux
請執行 `sha256sum -c --ignore-missing SHA256SUMS`。

| 作業系統 | 支援版本 | 套件 |
| --- | --- | --- |
| Windows | Windows 10 與 11，x64 與 Arm64 | `windows-x64.zip` 或 `windows-arm64.zip` |
| macOS | macOS 11 以上版本，Apple 晶片與 Intel | `macos-universal.dmg` |
| Linux | x64 與 Arm64，使用 X11 或 Wayland | `.AppImage` 或 `.tar.gz` |

檔名開頭包含版本號，例如 `oxidemerge-<version>-windows-x64.zip`。

### Windows

將套件解壓縮後，執行 `oxidemerge.exe` 即可，不需要安裝程式。

### macOS

開啟 DMG 檔，將 **OxideMerge** 拖移到「**應用程式**」。

本應用程式採用臨時簽署，尚未經過 Apple 公證。若 macOS 在第一次開啟時阻擋本程式，請先嘗試開啟一次，再到「**系統設定 → 隱私權與安全性**」按一下「**強制打開**」。
詳情請參閱 [macOS 簽署說明](docs/macos-signing.md)（英文）。

### Linux

- **AppImage：** 可在 Ubuntu 20.04、RHEL 8、Debian 10 及更新版本上執行。
  先以 `chmod +x <filename>.AppImage` 將檔案設為可執行，再啟動它。
  若系統無法使用 FUSE，請在啟動時加上 `--appimage-extract-and-run`。
  若要更新到最新版本，請以
  [AppImageUpdate](https://github.com/AppImageCommunity/AppImageUpdate) 更新它；
  它只會下載變更的部分。
- **TAR.GZ：** 內含程式、桌面項目檔與圖示。

檔案對話框使用 `xdg-desktop-portal`，大多數桌面環境都已內建。
若要顯示中文、日文與韓文，請安裝 Noto Sans CJK 等字型。

## 快速入門

OxideMerge 啟動後會顯示起始頁。您可以用下列任一方式開始比較：

- 輸入或瀏覽要比較的檔案或資料夾，再按一下「**比較**」。
- 將檔案或資料夾拖放到視窗中。
- 按一下最近使用的比較。

第一次使用時，可以按一下「**開啟範例**」試用一個小型範例。

### 比較兩個檔案

1. 開啟兩個檔案，差異會以並排方式醒目提示。
2. 使用「**比較**」選單跳到下一個或上一個差異。
3. 使用「**合併**」選單將變更複製到另一側。
4. 儲存檔案。

### 比較兩個資料夾

1. 開啟兩個資料夾，並視需要啟用子資料夾比較。
2. 選取項目即可預覽，或在獨立的比較分頁中開啟。
3. 使用「**所有差異**」一起檢視所有變更過的文字檔。

### 合併三個檔案

請依下列順序開啟檔案：**您的版本、基底版本、另一方的版本**。
基底版本是另外兩個版本共同的原始版本，會顯示在中間窗格。

1. 選擇「**合併 → 自動合併**」，合併所有不衝突的變更。
2. 窗格上方的合併列會顯示剩餘的衝突數。每個衝突都可以採用左側、右側或兩側的變更，也可以手動編輯後標示為已解決。
3. 沒有剩餘衝突時，選擇「**完成合併**」。仍有衝突時，「**儲存草稿**」會在您確認後儲存結果，但草稿並不是已解決的合併。

您也可以直接開啟一個含有衝突標記的檔案。

### 合併三個資料夾

三方資料夾合併會將結果寫入中間的資料夾。「**合併 → 自動合併資料夾...**」會先列出預計的複製、刪除與合併項目，經您確認後才會變更檔案。

OxideMerge 會檢查輸入並保留副本，以便復原中途停止的合併：

- 若有項目在計畫產生後又被變更，就不會合併任何項目。
- 若您停止合併，或某項變更失敗，OxideMerge 會嘗試復原已完成的所有變更。
  若有檔案無法還原，會保留復原副本並顯示其位置，方便您手動還原。
- 每項變更都會先寫入設定資料夾中的復原日誌。若 OxideMerge 在合併期間結束（當機、強制結束或斷電），
  中間資料夾可能只合併了一部分：「**工具 → 操作紀錄**」會列出這次合併，「**復原**」（或
  `oxidemerge --merge-recover`）會撤銷合併寫入的內容，之後被其他程式變更的檔案則維持原狀。
  這並不是「全部完成或全部不做」的交易。請參閱[自動合併資料夾](docs/user-guide.zh-TW.adoc#folder-merge)。

### 同步兩個資料夾

在雙向資料夾比較中，從工具列或「**合併**」選單選擇「**同步資料夾...**」。比較必須包含子資料夾，並且已經完成。

1. 選擇模式。「**鏡像 左 → 右**」（或右 → 左）會讓目的地與來源一致，並刪除只有目的地才有的項目。「**以左側更新右側**」（或以右側更新左側）只複製新增與變更的檔案。「**雙向同步**」會要求指定共同基準資料夾，並預覽兩個方向的變更。
2. 檢視預覽。此時尚未變更任何檔案。每個項目都會顯示將發生的動作與原因。鏡像計畫會在「**重新命名**」下列出來源中重新命名或移動過的檔案。鏡像與更新計畫可匯出為 JSON。
3. 選擇「**套用變更…**」並確認。大量刪除時會再確認一次。套用期間，對話框會顯示正在變更的檔案。

每次變更前，OxideMerge 都會確認檔案仍與預覽時相同；預覽後被編輯過的檔案不會被覆寫。被取代或刪除的檔案會保存在復原日誌，直到同步完成為止，所以 OxideMerge 下次啟動時能提議復原未完成的變更。
復原日誌與可用空間檢查的詳情，請見 [使用者指南](docs/user-guide.zh-TW.adoc#folder-sync)。

<a id="指令列"></a>

## 命令列

以下範例假設 `oxidemerge` 已加入 `PATH` 環境變數。若尚未加入，請改用程式的完整路徑。
macOS 的程式通常位於 `/Applications/OxideMerge.app/Contents/MacOS/oxidemerge`。

```sh
# 比較兩個文字檔
oxidemerge old.txt new.txt

# 比較兩個資料夾及其子資料夾
oxidemerge -r old-folder new-folder

# 合併三個檔案，並將中間窗格儲存到另一個檔案
oxidemerge mine.txt base.txt theirs.txt -o merged.txt

# 開啟含有合併衝突標記的檔案
oxidemerge conflict.txt

# 不開啟視窗，匯出包含文字差異的資料夾報告
oxidemerge -r old-folder new-folder --report report.html --report-diffs
```

### 常用選項

| 選項 | 說明 |
| --- | --- |
| `-r` | 包含子資料夾。 |
| `-f "*.rs;!target/"` | 篩選資料夾內容。 |
| `-t text`、`-t binary`、`-t image`、`-t web` | 指定比較類型。 |
| `-o <file>` | 將合併結果儲存到另一個檔案。 |
| `--ignore-case`、`--ignore-eol`、`--ignore-comments` | 忽略大小寫、換行字元或註解。 |
| `--structured` | 在資料夾比較中，將結構相同的 JSON、XML、TOML 與 YAML 檔案視為相同。 |
| `--rules <name-or-path>` | 使用比較規則檔。 |
| `--rev <revision>` | 將單一檔案或資料夾與 Git、Subversion 或 Mercurial 修訂版本比較（亦可用 `--git-rev`）。 |
| `--rev-left <rev> --rev-right <rev>` | 比較檔案或資料夾的兩個修訂版本；`--commit <rev>` 比較某個提交與其父提交（Git 與 Mercurial），`--revision-scope changed` 只保留變更的檔案。 |
| `-L <title>` | 依序為下一側指定標題，與 `diff -L` 相同（Subversion 會傳入）。 |
| `--report <file>` | 匯出 `.html`、`.pdf` 或 `.xml` 報告；資料夾比較也可匯出 `.csv` 或 `.txt`。 |
| `--report-diffs` | 在資料夾的 HTML 或 PDF 報告中加入文字差異。 |
| `--report-hide-paths` | 在資料夾報告中以左側、中間、右側稱呼資料夾，而不顯示其路徑。 |
| `--page-size a4\|letter`、`--portrait`、`--unified`、`--whole-file` | 設定 `.pdf` 報告的版面：紙張大小、直式頁面、兩個檔案以單欄顯示，或顯示完整檔案而非只顯示差異與 `--context` 行前後文。 |
| `--slideshow` | 匯出每張投影片顯示一個差異的 HTML 投影片。 |
| `--patch <file>` | 從雙向檔案或資料夾比較產生修補檔。 |
| `--cli` | 不開啟視窗直接比較，適合在指令碼中使用。 |

`--cli`、`--report` 與 `--patch` 都不會開啟視窗。在 Windows 上，也可以使用 `/r`、`/f`、
`/o` 等支援的 WinMerge 格式參數。執行 `oxidemerge --help` 可查看所有選項。
完整的選項說明與指令碼範例，請參閱[使用者指南](docs/user-guide.zh-TW.adoc)。

### 指令碼使用的結束代碼

| 代碼 | 意義 |
| --- | --- |
| `0` | 內容相同。 |
| `1` | 內容不同。 |
| `2` | 發生錯誤。 |

由版本控制系統啟動或使用 `-o` 的三方合併，只有在結果已完成時才以 `0` 結束；草稿或未完成就關閉視窗則以 `1`
結束。下列分析與同步指令各有自己的結束代碼。

### 審閱與分析指令

```sh
oxidemerge --merge-plan left.txt base.txt right.txt --report merge-plan.json
oxidemerge --validate-merge merged.txt left.txt base.txt right.txt --report validation.json
oxidemerge --semantic --format json old.json new.json --report semantic.html
oxidemerge --semantic left.yaml base.yaml right.yaml --report conflicts.json
oxidemerge --review-summary review.oxmreview --report review-summary.json
oxidemerge --baseline-left git:v1.0:/path/to/repo --baseline-right git:v1.1:/path/to/repo --release-report release.html
oxidemerge --impact old-folder new-folder --report impact.json
```

這些指令會以 JSON、HTML 或 XML 格式輸出分析報告。分析報告使用獨立且有版本編號的格式，
其他報告的格式不受影響。這些指令絕不會覆寫輸入檔案，也不會將報告寫入輸入資料夾內。

| 代碼 | 意義 |
| --- | --- |
| `0` | 成功，或沒有差異。 |
| `1` | 發現差異或警告。 |
| `2` | 發生錯誤，例如無法讀取基準路徑。 |
| `3` | `--validate-merge` 發現問題。 |

### 資料夾同步指令

```sh
# 規劃將來源鏡像到目的地；不會變更任何檔案
oxidemerge --sync-plan mirror source destination --report plan.json
# 再次檢查每個檔案後套用計畫
oxidemerge --sync-apply plan.json --yes source destination
# 復原未完成的同步
oxidemerge --sync-recover
# 復原未完成的自動三方資料夾合併
oxidemerge --merge-recover
```

`--sync-plan` 可指定 `mirror` 或 `update`，加上 `--sync-links` 可將符號連結以連結本身同步（macOS 與 Linux）。
計畫檔只包含相對路徑，另記錄篩選條件與兩個資料夾路徑的指紋，而不記錄路徑本身。`--sync-apply` 會重新比較資料夾，只要計畫中的任何項目已變更、篩選條件不同，或計畫是為其他資料夾製作的，就會拒絕套用。
只有修改時間更新、內容不變的檔案仍符合計畫。

| 代碼 | 意義 |
| --- | --- |
| `0` | 沒有需要做的事（`--sync-plan`）、所有變更都已套用（`--sync-apply`），或已全部復原（`--sync-recover`）。 |
| `1` | `--sync-plan` 發現變更或衝突。 |
| `2` | 發生錯誤，或計畫被拒絕且未變更任何檔案。 |
| `4` | 套用失敗或被停止，所有變更都已復原。 |
| `5` | 部分套用：有些變更無法復原。`--sync-recover` 未能全部復原時也會傳回此代碼。輸出中列出的復原日誌會保留。 |

`--merge-recover` 會輸出同類的 JSON 摘要；全部復原或沒有需要復原的項目時以 `0` 結束，有項目無法復原時以 `5` 結束。

### 工作

工作檔（`.oxjob`，JSON 格式）依序列出要執行的比較、報告、同步計畫與同步：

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
oxidemerge --job nightly.oxjob --yes
```

每個工作的執行方式與對應的命令相同。路徑相對於工作檔所在的資料夾；路徑中會展開
`${env:NAME}` 與 `${input:NAME}`（`${input:NAME}` 先讀 `OXIDEMERGE_INPUT_NAME`，再讀 `NAME`），
工作檔不會指定任何命令或命令殼層。同步工作必須在檔案中設定 `"apply": true`，
並在命令列加上 `--yes`。報告或修補檔若位於工作檔所在資料夾之外，也需要 `--yes`。
除非設定 `"continue_on_error": true`，否則會在第一個失敗的工作停止。執行後會輸出 JSON 摘要，
並傳回所有工作中數值最大的結束代碼；檔案在第一個工作之前就未通過檢查時，只會輸出錯誤並以 2 結束。
`--dry-run` 會列出每個工作會讀取與寫入的內容，但不執行。完整的欄位說明請參閱使用者指南。

在程式中，「**檔案 → 專案與工作 → 另存為工作...**」可將資料夾比較存成工作（磁碟上的資料夾，或與其修訂版本比較的資料夾），「**檔案 →
專案與工作 → 執行工作...**」可執行工作檔並列出結果；含有同步工作，或會寫入資料夾之外的工作檔，
要在您允許變更後才會執行。

## Git 與檔案管理員整合

### Git

OxideMerge 可以作為 Git 的圖形化比較與合併工具。請先將 `oxidemerge` 加入 `PATH`，再於 Bash 或 Git Bash 等相容 POSIX 的命令殼層中執行下列指令：

```sh
git config --global diff.tool oxidemerge
git config --global difftool.oxidemerge.cmd 'oxidemerge "$LOCAL" "$REMOTE"'
git config --global merge.tool oxidemerge
git config --global mergetool.oxidemerge.cmd \
  'oxidemerge "$LOCAL" "$BASE" "$REMOTE" -o "$MERGED" --dl Local --dr Remote --wl --wr'
git config --global mergetool.oxidemerge.trustExitCode true
```

> [!IMPORTANT]
> 先前版本的說明設定的是 `trustExitCode false`。設為 `false` 時，Git 只看合併檔案是否有變更，因此會把
> 仍有衝突、已儲存的**草稿**視為已解決。從 0.9.13 起，OxideMerge 只有在結果已完成時才以 `0` 結束：請如上
> 設定 `trustExitCode true`。0.9.12 及更早版本在 Git 啟動的合併結束時一律以 `0` 結束，不論是否仍有衝突、
> 是否已儲存，因此搭配這些版本時，`true` 連未動過的檔案也會視為已解決，`false` 則會把已儲存的草稿視為已解決。請參閱使用者指南中的
> [Git](docs/user-guide.zh-TW.adoc#git)。

- `git difftool` 可比較個別檔案；`git difftool --dir-diff` 會開啟資料夾比較。
- `git mergetool` 可用來解決衝突。請檢視三個版本，將變更合併到中間窗格，沒有剩餘衝突時選擇「**完成合併**」。結果會寫入 Git 指定的合併輸出檔案，基底檔案不會變更。

若程式不在 `PATH` 中，請在上述指令中使用完整路徑。
詳情請參閱 [使用者指南](docs/user-guide.zh-TW.adoc)。

### Subversion、Mercurial 與 Perforce

`svn diff --diff-cmd oxidemerge` 可直接使用。OxideMerge 接受 Subversion 傳入的 `-u` 選項，
並顯示 `-L` 指定的修訂版本名稱。Mercurial（`extdiff` 與 `merge-tools`）與
Perforce （`P4DIFF`、`P4MERGE`，或 P4V 的 Diff 與 Merge 偏好設定）需分別設定。
Subversion 的 `merge-tool-cmd` 與 Perforce 的 `P4MERGE` 可以直接設為 `oxidemerge`：
檔案會重新排列；除非結果已完成，否則 OxideMerge 會以結束代碼 1 離開，衝突維持未解決。P4V 不會讀取
結束代碼：請等合併列顯示「已完成」後再選擇「Accept Merged」（接受合併結果）。
請參閱使用者指南中的 [Subversion、Mercurial 與 Perforce](docs/user-guide.zh-TW.adoc#other-vcs)。

### 檔案管理員

若要將 OxideMerge 加入檔案管理員，請使用「**工具**」選單，或以已安裝的程式執行
`oxidemerge --register-shell`。若要移除，請執行 `oxidemerge --unregister-shell`。

- **Windows 檔案總管：** 從右鍵選單比較選取的檔案或資料夾。Windows 11 的命令位於「**顯示其他選項**」中。
- **macOS Finder：** 使用 OxideMerge 的「快速動作」與「服務」。
- **Linux：** 使用 Nautilus、Nemo 或 Dolphin 中的選單命令。

您可以立即比較選取的項目，也可以先用「**選為左側**」或「**選為中間**」標記一個項目，
稍後再選擇另一個項目。這些命令會從註冊時的位置啟動程式；若搬移了程式，請重新註冊。

## 設定

使用「**選項**」可變更比較設定、外觀與語言。OxideMerge 會將設定儲存在下列檔案：

| 作業系統 | 設定檔 |
| --- | --- |
| Windows | `%APPDATA%\OxideMerge\config.json` |
| macOS | `~/Library/Application Support/OxideMerge/config.json` |
| Linux | `~/.config/OxideMerge/config.json` |

- **可攜式使用：** 在程式所在的資料夾中建立空白的 `oxidemerge.json` 檔案，設定就會儲存在該處。
- **獨立設定：** 將 `OXIDEMERGE_CONFIG_DIR` 環境變數設為另一個資料夾。

### 篩選器

檔案篩選器決定資料夾比較要顯示哪些項目：

- 以 `;` 分隔多個條件。
- 在條件前加上 `!`，可排除符合的項目。
- 在條件結尾加上 `/` 或 `\`，表示比對資料夾。

例如 `*.rs;*.toml;!target/` 會顯示 Rust 與 TOML 檔案，並隱藏 `target` 資料夾。
您也可以使用 WinMerge 的 `.flt` 檔案，請將它們放在設定資料夾內的 `Filters` 資料夾中。

### 比較規則

比較規則決定要忽略哪些差異。請透過「**選項 → 比較規則**」管理 `.oxrules` 檔案。
規則檔可以忽略特定行、取代文字，以及忽略整個文字區塊。規則可以匯入與匯出，方便其他專案或團隊成員使用。每個資料夾比較都可以使用自己的規則檔。

### 語言

內建翻譯位於 [lang/](lang)。若要新增或修改翻譯：

1. 將 `lang/en.json` 複製為 `<code>.json`，例如 `nl.json`。
2. 將 `_name` 設為該語言本身的名稱，例如 `Nederlands`。語言選單會顯示這個名稱。
3. 翻譯其他的值，但不要變更 `{placeholder}` 名稱。
4. 將檔案放在程式旁邊或設定資料夾內的 `Languages` 資料夾中。

缺少的訊息，以及預留位置有誤的翻譯，會以英文顯示。

## 說明文件與求助

- [使用者指南](docs/user-guide.zh-TW.adoc)：比較與合併的操作方式、比較選項、快速鍵、Git 整合與疑難排解。
- [英文使用者指南](docs/user-guide.adoc)。
- `main` 上最新版本的 PDF 使用者指南：[繁體中文](docs/dist/oxidemerge-user-guide.zh-TW.pdf)與
  [英文](docs/dist/oxidemerge-user-guide.pdf)。每個發行版本也附有該版本的指南。
- [支援的格式](docs/supported-formats.zh-TW.md)：各種檔案類型的比較方式、哪些可以編輯與儲存，以及其限制。
- [分析指南](docs/analysis-guide.md)：合併驗證、語意比較、審閱工作區、版本摘要與潛在影響，以及合併檢查與
  資料夾合併復原能保證與不能保證的事項（英文）。
- [效能測試](docs/benchmarks.md)：效能量測結果與量測方式（英文）。
- [功能比較](docs/OxideMerge_Feature_Comparison.md)：OxideMerge 與
  WinMerge、Meld、Beyond Compare、Araxis Merge 文件所列功能的對照（英文）。
- [變更紀錄](CHANGELOG.md)：各版本的變更內容（英文）。
- [開發指南](docs/development.zh-TW.md)：如何建置、測試與發布 OxideMerge。

在程式中按 **F1** 或按一下 **?** 按鈕，即可開啟「**說明與快速鍵**」。
其中列出鍵盤與滑鼠操作，並顯示設定檔的儲存位置。在 macOS 上，多數快速鍵以 Command 鍵取代 Ctrl 鍵；程式會依您的作業系統顯示正確的按鍵。

## 已知限制

### 檔案與資料夾

- 儲存編輯過的壓縮檔時，會以新的壓縮檔取代原始檔案。以審閱快照或網頁的頁面樹狀結構開啟並當作資料夾的內容仍為唯讀，已簽署的套件與 RAR 壓縮檔也是。不支援分割成多個部分的壓縮檔。
- 解譯器外掛程式會執行外部命令，在檔案比較、完整內容的資料夾比較、命令列與報告中的行為都相同，且一律優先於 OxideMerge 自行讀取的方式。PDF 與 Office 預設組態需要另行安裝轉換工具。
- 資料夾同步會逐一變更檔案，其他程式可能會看到部分檔案已變更、其餘檔案仍未變更的狀態。
  同步只在您啟動時執行，不會持續監看變更。重新命名或移動過的檔案會在目的地中移動，
  只改變大小寫或重音寫法的也一樣；但若新舊位置位於不同磁碟，則會先複製再刪除。只改變大小寫的資料夾，以及其他只有大小寫或拉丁字母重音寫法（組合或分解）不同的名稱，都不會被變更。
  符號連結也一樣，除非開啟 *將符號連結以連結本身複製*（`--sync-links`）；此功能僅適用於 macOS 與 Linux。

### 文字

- 文字窗格主要用於檢視與合併變更，並非完整的編輯器。可以在游標處輸入、跨行選取，並以 Alt+ 拖曳選取欄，但內嵌檢視僅供檢視。

### 其他檔案類型

- 啟用自動格式化時，JSON 與 XML 檔案為唯讀。若要編輯或合併，請關閉此功能。
- 網頁比較不會執行 JavaScript，因此可能缺少網頁指令碼加入的內容。
- 不支援需要登入的網頁，這類網頁可能只會顯示登入畫面。
- OxideMerge 自行讀取的文件、試算表與程式，是以讀取到的文字比較，而非以檔案本身比較：版面、字型、公式等格式中的其他內容並不會被比較，且比較為唯讀。
  PDF 記錄的是各字形的位置而非詞語，因此分欄、表格與連字可能無法完全還原。
  舊版 Word `.doc`、PowerPoint `.ppt` 與 Excel `.xls` 尚未支援，請改用外掛程式。
- 有結構標籤的 PDF 會依標籤產生「**格式化**」檢視。沒有標籤但能選取文字的 PDF，
  則推斷標題與段落，並顯示「**格式化（推斷）**」。這種方式最適合單欄文件，多欄與表格的閱讀順序可能有誤。
  沒有文字層的掃描檔須先進行光學字元辨識，才能比較文字。格式化檢視不比較填色、字型、框線、公式與圖表。

### Linux

- AppImage 需要 glibc 2.28 或更新版本。在 RHEL 7 與 CentOS 7（glibc 2.17）上，它會立即停止並顯示
  `GLIBC_2.xx not found`。
- AppImage 的視窗使用系統的 X11 或 Wayland 用戶端函式庫，所有桌面環境都有。在沒有這些函式庫的系統上
  （例如透過 `ssh -X` 使用的伺服器），視窗無法開啟；請從終端機啟動 AppImage，它會在終端機中列出要安裝的套件：
  Debian 與 Ubuntu 為 `libx11-6 libx11-xcb1 libxcb1 libwayland-client0`，RHEL 與 Fedora 為
  `libX11 libX11-xcb libxcb libwayland-client`。命令列與報告不需要這些函式庫。
- 在 RHEL 8.4 及其他 Mesa 早於 21 的系統上，若 OpenGL 以軟體繪製（llvmpipe），例如在虛擬機器中或透過遠端桌面，從原始碼建置的程式可能在視窗開啟時當機：Mesa 的 `glXSwapIntervalEXT`
  會呼叫其軟體繪製器沒有的函式。0.9.10 起的 AppImage 會避開這個呼叫（請參閱
  [開發指南](docs/development.zh-TW.md#為-mesa-21-之前的版本修補-glutin)）；0.9.10 之前的版本同樣會當機。
  命令列仍可使用。否則請更新 Mesa（RHEL 8.7 及更新版本不受影響），或改用 Wayland 工作階段，
  在那裡視窗透過 EGL 而非 GLX 繪製。

### 介面與整合

- 支援 WinMerge 專案檔與篩選器檔案，但不支援 WinMerge 的外掛程式動態連結程式庫與指令碼。
- Perforce 沒有「與修訂版本比較」（單一修訂版本與工作複本比較），但「比較兩個修訂版本」可以讀取 Perforce
  的 depot 與工作區路徑。在 Windows 上，Mercurial 只能開啟 ANSI 字碼頁能表示的檔名，
  這與 `hg` 本身的限制相同。Subversion 或 Perforce 伺服器仍可能要求 OxideMerge 無法提供的登入，
  請先使用 `svn` 或 `p4` 登入。P4V 使用自己的參數字串。請等 OxideMerge 的合併列顯示「已完成」後，再於 P4V 選擇「Accept Merged」（接受合併結果）；
  只關閉比較視窗無法確認結果已完成合併。
- 各語言翻譯由機器輔助完成，尚未經母語人士審閱。

## 開發

若要從原始碼建置 OxideMerge，請先透過 [rustup](https://rustup.rs/) 安裝 Rust 工具鏈。
Linux 另需要 C 與 C++ 編譯器；Windows 與 Linux 也需要 Perl 來建置 OpenSSL（請參閱
[開發指南](docs/development.zh-TW.md#從原始碼建置)）。接著在儲存庫資料夾中執行：

```sh
cargo build --release --locked
cargo test --locked
```

建置完成的程式位於 `target/release/oxidemerge`，Windows 則為
`target/release/oxidemerge.exe`。執行 `make demo` 可開啟範例資料夾比較。

建置指令、測試、持續整合與發布步驟，請參閱[開發指南](docs/development.zh-TW.md)。

## 參與貢獻

歡迎回報問題、提出功能建議、改善文件或協助翻譯。您可以在
[GitHub 問題回報頁面](https://github.com/kuopinghsu/OxideMerge/issues)提出問題，或送出合併請求。
修改程式碼時，請依照[開發指南](docs/development.zh-TW.md)操作，並在送出合併請求前執行相關檢查。

## 安全性

若要回報安全性問題，請參閱 [SECURITY.md](SECURITY.md)（英文）。
該文件也說明 OxideMerge 如何處理不受信任的檔案，以及如何檢查相依套件。

## 授權條款

OxideMerge 採用 [MIT 授權條款](LICENSE)發布。

發行版本也包含採用各自寬鬆授權條款的第三方程式碼，列於 [`deny.toml`](deny.toml)：`Cargo.lock` 中的 Rust 套件，以及為 SFTP 編譯進來的 C 函式庫 libssh2（BSD 3-Clause）與 OpenSSL（Apache 2.0）。

RAR 壓縮檔是以同樣編譯進來的 UnRAR 程式庫（作者 Alexander Roshal）讀取，該程式庫並非開放原始碼：
依 UnRAR 授權條款（`unrar_sys` 套件中的 `vendor/unrar/license.txt`），其原始碼可免費用於任何軟體以處理 RAR 壓縮檔，但不得用來開發與 RAR（WinRAR）相容的壓縮程式，也不得用來重現屬於專有技術的 RAR
壓縮演算法。
