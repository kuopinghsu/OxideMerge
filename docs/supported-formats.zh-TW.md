# 支援的格式

[English](supported-formats.md) | 繁體中文

本頁說明 OxideMerge 會比較哪些檔案、如何比較，以及其中哪些可以編輯與儲存。內容描述 `main` 分支的
0.9.13（尚未發行），並於 2026 年 12 月 21 日對照程式核對。各檢視的操作方式請參閱
[使用者指南](user-guide.zh-TW.adoc)；本頁只連結到相關章節，不重複其內容。若本頁與程式的行為不一致，
以程式為準，本頁應予修正。

能讀取某種格式，不代表能編輯它。多數文件格式是「擷取」後比較：OxideMerge 比較的是從檔案中讀出的文字、
數值或結構，而且是唯讀的，並不是建立該檔案的程式所呈現的樣子。

README、使用者指南與[功能比較](OxideMerge_Feature_Comparison.zh-TW.md)對各種格式的說明都以本頁為準。
`make docs-check` 會將本頁列出的副檔名與程式本身的清單比對，並開啟[可試用的範例](#可試用的範例)中的每一組檔案。

## 如何決定比較類型

在視窗中開啟檔案時，第一條符合的規則決定比較類型：

1. 任一側是網址、每一側都是本機 `.html` 或 `.htm` 檔案，或選擇「比較方式 → 網頁」（`-t web`）：
   [網頁](#網頁)。
2. 每一側都是資料夾：資料夾比較。只有部分是資料夾時，會比較各資料夾中的同名檔案。
3. 每一側都是沒有轉換器處理的[壓縮檔](#壓縮檔)：解開後以資料夾比較。
4. 每一側都有[影像](#影像)副檔名，而且並非每一側都由[解譯器外掛程式](user-guide.zh-TW.adoc#unpackers)讀取：
   影像比較。
5. 沒有轉換器處理的某一側，前 8 KiB 中含有 NUL 位元組，且沒有 UTF-16 位元組順序標記：
   [二進位](#二進位檔)比較。有影像副檔名的檔案不算在內，因此影像與文字檔會以文字比較。
6. 其他都以[文字](#文字)比較。由轉換器處理的檔案（先看[解譯器外掛程式](user-guide.zh-TW.adoc#unpackers)，
   再看 OxideMerge 自行[擷取](#文件活頁簿與簡報)的格式），會以轉換器產生的文字比較。

`-t text`、`-t binary`、`-t image` 與 `-t web`（視窗中的「比較方式」亦同）可強制指定類型。
「表格」、「格式化」、「語意」與「樹狀」是文字比較的檢視，從窗格上方選擇；在命令列上，`--semantic`
會產生結構化報告。

不開啟視窗的命令列（`--cli`、`--report`、`--patch`）依循相同的規則，但有兩點不同：壓縮檔也可以與資料夾比較；
另外，無法讀取的影像會以位元組比較，並顯示附註；若以 `-t image` 指定為影像，則視為錯誤。

有結果檔的合併（`-o`，或由版本控制系統啟動的合併）處理的是檔案本身，因為從文件讀出的文字無法存回成文件。
文件、活頁簿、簡報與 ELF 程式會以位元組開啟，筆記本以其 JSON 文字開啟，網頁則以 HTML 原始碼開啟。
壓縮檔仍以資料夾開啟，而且不會寫入結果：該合併會維持未解決。

## 格式摘要

下表中的格式都由 OxideMerge 自行讀取，不需要其他程式。每一列都可以比較兩個或三個檔案。

| 檔案 | 開啟方式 | 比較的內容 | 編輯與儲存 | 三方合併 | 報告 |
|---|---|---|---|---|---|
| [文字](#文字)、原始碼，以及下列以外的所有檔案 | 文字 | 各行與行內的文字 | 可以 | 先自動合併，再手動處理 | 文字 |
| [表格](#表格)：`.csv`、`.tsv`、`.tab` | 表格 | 列與儲存格；兩個檔案時可依鍵比對 | 可以，逐格編輯 | 以文字合併 | 文字 |
| [結構化資料](#結構化資料)：JSON、XML、TOML、YAML | 文字；可選擇「語意」，兩個檔案時也可選擇「樹狀」 | 各行，或依路徑比較值 | 可以；「語意」可複製值 | 以文字合併，或合併「語意」中無衝突的變更 | 文字、分析 |
| [文件](#文件活頁簿與簡報)：Word、PDF | 格式化 | 擷取的文字或區塊 | 不行 | 不行 | 文字 |
| [文件](#文件活頁簿與簡報)：OpenDocument 文件、RTF | 文字 | 擷取的文字 | 不行 | 不行 | 文字 |
| [活頁簿](#文件活頁簿與簡報)：Excel、OpenDocument | 表格 | 儲存的儲存格值 | 不行 | 不行 | 文字 |
| [簡報](#文件活頁簿與簡報)：PowerPoint | 格式化 | 擷取的文字或區塊 | 不行 | 不行 | 文字 |
| [Jupyter 筆記本](#jupyter-筆記本) | 文字 | 儲存格的原始碼，不含輸出 | 不行 | 使用 `-o` 時以 JSON 檔案合併 | 文字 |
| [ELF 程式](#elf-程式)、程式庫與目的檔 | 文字 | 標頭、區段與符號 | 不行 | 不行 | 文字 |
| [二進位檔](#二進位檔)：其他二進位檔 | 十六進位 | 位元組 | 可以，逐位元組編輯 | 手動 | 無 |
| [影像](#影像)：PNG、JPEG、GIF、BMP、ICO、TIFF、WebP、TGA、Netpbm | 影像 | 像素 | 可儲存複製過來的區域；[JPEG 會略微失真](#影像) | 手動 | 無 |
| [壓縮檔](#壓縮檔)：ZIP 類、TAR、7z | 資料夾 | 其中的檔案 | 可以，寫回壓縮檔 | 以資料夾合併，不能使用 `-o` | 資料夾 |
| [壓縮檔](#壓縮檔)：RAR、已簽署的套件 | 資料夾 | 其中的檔案 | 不行 | 不行 | 資料夾 |
| [網頁](#網頁) | 網頁 | 區塊、可見的文字、原始碼或下載的檔案 | 不行 | 使用 `-o` 時以 HTML 原始碼合併 | 文字或資料夾 |

「報告」欄對應到[各比較類型的報告](#各比較類型的報告)中的列。舊版 Office 檔案（`.doc`、`.xls`、`.ppt`）與
OpenDocument 簡報（`.odp`）不會擷取；請參閱[需要外掛程式的格式](#需要外掛程式的格式)。

## 文字

- **偵測：** 沒有被上述任何規則處理的檔案，一律以文字比較。
- **編碼：** 會依 UTF-8、UTF-16LE 或 UTF-16BE 的位元組順序標記讀取。沒有標記時，有效的 UTF-8 檔案以
  UTF-8 讀取，其他檔案則推測其編碼。為窗格選擇其他編碼時，會以該編碼重新讀取檔案。儲存時會保留每個
  檔案的換行字元、編碼與位元組順序標記。
- **大小：** 沒有固定上限。開啟的檔案合計達 32 MiB 以上時，會在背景載入。需要超過約 2 GiB 記憶體的兩個檔案
  （合計約 580 MB）會分段比較，且為唯讀；請參閱[比較非常大的檔案](user-guide.zh-TW.adoc#large-files)。
- **檢視：** 並排或內嵌；內嵌檢視無法編輯。
- **合併：** 三方合併會寫入中間窗格或另一個輸出檔；請參閱[合併檔案](user-guide.zh-TW.adoc#merging)與
  [草稿與已完成的合併](user-guide.zh-TW.adoc#safe-merge)。
- **指南：** [比較文字](user-guide.zh-TW.adoc#text-comparison)。

## 表格

- **偵測：** `.csv`（自動偵測分隔字元）、`.tsv` 與 `.tab`（定位字元）。`.csv` 第一行若是 Excel 的
  `sep=`，即以它為準；否則會在前 20 個非空白行中評估逗號、分號、定位字元與 `|`，同分時採用逗號。
- **檢視：** 預設開啟「表格」檢視。兩個或三個檔案會逐列比較；「鍵欄」會依鍵比對兩個檔案的列，超過
  2,000,000 筆記錄時改依位置比較。命令列的 `--table` 可依鍵比對更大的檔案。
- **各欄規則：** [表格設定檔](user-guide.zh-TW.adoc#table-profiles)可設定容許誤差、單位、日期格式與不同的欄名。
  命令列的 `--table` 可依記錄比較。
- **編輯：** CSV 或 TSV 檔案的儲存格可以編輯並儲存；編輯欄位以外的引號與換行字元維持原狀。以表格顯示的
  活頁簿為唯讀。
- **報告：** 鍵欄比對的結果會加入 HTML、投影片與 XML 文字報告。
- **指南：** [比較表格](user-guide.zh-TW.adoc#table-compare)與[鍵欄](user-guide.zh-TW.adoc#table-keys)。

## 結構化資料

- **偵測：** 依副檔名判斷；JSON 與 XML 也會依內容判斷。
  - JSON：`.json`、`.geojson`、`.jsonl`、`.har`、`.ipynb`（未擷取時）、`.webmanifest`，或以 `{` 或 `[`
    開頭且能解析為 JSON 的文字。
  - XML：`.xml`、`.xsd`、`.xsl`、`.xslt`、`.svg`、`.xaml`、`.csproj`、`.vbproj`、`.vcxproj`、`.props`、
    `.targets`、`.resx`、`.nuspec`、`.wsdl`、`.pom`、`.plist`、`.config`、`.manifest`、`.rss`、`.atom`、
    `.gpx`、`.kml`，或以 `<?xml` 開頭的文字。HTML 不視為 XML。
  - TOML：`.toml`。YAML：`.yaml`、`.yml`。
  - 命令列的 `--semantic` 依第一個檔案決定格式：`.xml`、`.toml`、`.yaml` 與 `.yml` 依其格式讀取，其他檔案
    都以 JSON 讀取。`--format` 可指定其他格式。
- **檢視：** 預設為文字。「語意」（兩個或三個檔案）比較結構；「樹狀」（兩個檔案）以一棵對齊的樹顯示。
- **編輯：** 文字檢視以文字方式編輯。「語意」檢視只在編輯後的檔案能解析成預期的結構時，才會複製單一值，
  或在三方比較中合併無衝突的變更；衝突、無法明確配對的項目，以及沒有配對鍵時新增、移除與移動的陣列元素，
  則留待審查。
- **規則與檢查：** [語意設定檔](user-guide.zh-TW.adoc#semantic-profiles)可設定忽略的路徑、陣列配對鍵與容許誤差。
  JSON、YAML 與 TOML 可依 [JSON Schema](user-guide.zh-TW.adoc#schema-check) 檢查，也可作為完成合併的條件。
- **限制：** 每個檔案 16 MiB（TOML 與 YAML 為 4 MiB）、100,000 個節點、64 層；每個 YAML 檔案只能有
  一份文件，且不能有別名、複合鍵或自訂標籤；不支援 XML DTD、外部實體與 XML 1.1。含有多筆記錄的
  `.jsonl` 檔案不是單一的 JSON 文件，因此只比較其文字。
- **指南：** [語意比較](user-guide.zh-TW.adoc#semantic)、[樹狀檢視](user-guide.zh-TW.adoc#tree)，
  確切規則請參閱[分析指南](analysis-guide.md)（英文）。

## 文件、活頁簿與簡報

以內建的讀取器讀取，不需要其他程式。所有擷取的檢視都是唯讀、僅供比較，絕不會寫入原始檔案。

| 格式 | 副檔名 | 預設檢視 | 「格式化」檢視 |
|---|---|---|---|
| Word | `.docx`、`.docm`、`.dotx`、`.dotm` | 格式化 | 有 |
| OpenDocument 文件 | `.odt` | 文字 | 無 |
| RTF | `.rtf` | 文字 | 無 |
| PDF | `.pdf` | 格式化 | 有（加標籤的 PDF；含文字但未加標籤的 PDF 為「格式化（推斷）」） |
| Excel | `.xlsx`、`.xlsm`、`.xltx`、`.xltm` | 表格，每個工作表一個分頁 | 有 |
| OpenDocument 試算表 | `.ods` | 表格，每個工作表一個分頁 | 無 |
| PowerPoint | `.pptx`、`.pptm`、`.potx` | 格式化 | 有 |

- **比較的內容：** 讀取器擷取的文字、儲存格值與結構，而不是頁面版面、字型、填色、框線、圖表或繪製順序。
  活頁簿比較的是儲存的儲存格值；Excel 檔案的公式、合併的範圍與數字格式另外在
  [「公式與格式」](user-guide.zh-TW.adoc#table-profiles)中及以 `--table` 比較。不比較巨集與投影片備忘稿。「格式化」檢視會並排顯示標題、強調、清單、
  連結、表格與圖片（以說明與內容指紋表示），而且每一側都必須是同一類檔案。
- **正文以外的內容：** 各讀取器取用的內容不同：

  | | 註解 | 註腳 | 頁首與頁尾 | 追蹤修訂中已刪除的文字 |
  |---|---|---|---|---|
  | Word | 不比較 | 不比較 | 不比較 | 不比較 |
  | OpenDocument 文件 | 比較 | 比較 | 不比較 | 不比較 |
  | RTF | 不比較 | 比較 | 比較 | 不比較 |
  | Excel | 不比較 | – | 不比較 | – |
  | OpenDocument 試算表 | 比較，列入所在的儲存格 | – | 不比較 | – |

- **PDF：** PDF 記錄的是每個字符的位置，而不是文字，因此欄、表格與連字不一定會依畫面上的樣子讀出。
  加密的 PDF 會被拒絕。沒有文字層的掃描檔需要先經過 OCR。
- **合併：** 不支援。使用 `-o` 的合併會比較位元組；自動資料夾合併則將這類檔案視為整體，兩側都有變更時即為衝突。
- **限制：** 擷取的文字最多 16 MiB（其餘截斷並附註；簡報則會拒絕讀取）；ZIP 類文件的單一部分 64 MiB；
  PDF 或 RTF 檔案 256 MiB；PDF 另有 20,000 頁、500,000 個物件、每個串流 128 MiB、解碼後總計 1 GiB 的限制；
  活頁簿為 16,384 欄、1,048,576 列，「格式化」檢視中每個工作表 100,000 列、1,024 欄。
- **關閉擷取：** 關閉「選項 → 外掛程式」中的「將文件、簡報、試算表與 ELF 檔讀取為文字」後，這些檔案會依
  其他規則處理：ZIP 類文件會以[壓縮檔](#壓縮檔)開啟，筆記本則以 JSON 文字開啟。
- **指南：** [比較文件、試算表與程式](user-guide.zh-TW.adoc#documents)、
  [格式化檢視](user-guide.zh-TW.adoc#documents-formatted)與[限制](user-guide.zh-TW.adoc#documents-limits)。

## Jupyter 筆記本

- **偵測：** `.ipynb`。
- **比較的內容：** 每個儲存格的原始碼，並標示為程式碼、Markdown 或原始儲存格。輸出、執行次數與其他執行
  中繼資料不列入比較，因此未修改而重新執行的筆記本會比較為相同。無法擷取的筆記本會以其 JSON 文字比較。
- **限制：** 20,000 個儲存格。唯讀，並不是筆記本的合併編輯器。`git mergetool` 會把筆記本當作 JSON 檔案
  本身來合併，因此結果仍是有效的筆記本。

## ELF 程式

- **偵測：** `.so`、`.o`、`.ko`、`.elf`、`.axf`，以及沒有副檔名、但以 ELF 魔術位元組開頭的檔案。
- **比較的內容：** 以文字比較標頭、區段與符號，而不是機器碼。兩個檔案擷取出的文字相同，並不會因此就被
  判定為相同。
- **限制：** 4,096 個區段、100,000 個符號。唯讀；若要比較位元組，請選擇「比較方式 → 二進位」。
- **依位址、區段與符號：** `--firmware` 可從命令列比較 ELF、PE、COFF 與 Mach-O 程式、Intel HEX、
  Motorola S-record 與原始映像，以及連結對應檔（0.9.13）。請參閱
  [比較韌體與程式](user-guide.zh-TW.adoc#firmware-comparison)。

## 二進位檔

- **偵測：** 前 8,192 個位元組中含有 NUL 位元組（以 UTF-16 位元組順序標記開頭的檔案除外），或選擇
  「比較方式 → 二進位」（`-t binary`）。
- **檢視：** 並排的十六進位檢視與文字欄。「移動區塊」會標示位於不同位移的相同位元組：因插入或刪除而移動 128 個位元組以內的資料，
  以及移到更遠處或互換、至少 16 個位元組的區塊。
- **編輯：** 覆寫或插入位元組、複製差異並儲存。
- **大小：** 整個檔案會讀入記憶體。合計超過 2 GiB 的兩個檔案會分段比較，且為唯讀；請參閱
  [比較非常大的檔案](user-guide.zh-TW.adoc#large-files)。
- **報告：** 無，但分段比較的檔案可輸出 HTML 與 JSON；`--cli` 最多列出 100 個不同的範圍。
- **指南：** [比較二進位檔](user-guide.zh-TW.adoc#binary-comparison)。

## 影像

- **偵測：** `.png`、`.jpg`、`.jpeg`、`.gif`、`.bmp`、`.ico`、`.tif`、`.tiff`、`.webp`、`.tga`、`.pnm`、
  `.ppm`、`.pgm`、`.pbm`，只依副檔名判斷，而且每一側都要有這類副檔名。SVG 是 XML，會以文字開啟，
  請參閱下一項。
- **以影像比較 SVG 檔案：** 選擇「比較方式 → 影像」（文字上方也有按鈕）或使用 `-t image`，即可畫出 SVG 檔案並比較
  畫出的影像。這些影像為唯讀：SVG 檔案要以文字編輯與合併。
  - 大小：最長邊不到 2,048 像素的圖會放大整數倍，最多 128 倍；超過 4,096 像素的圖會縮小。每一側的倍率相同。
    標題會顯示兩種大小，例如 `96×64 → 2112×1408`。與其他格式的影像比較時，不會放大較小的圖。
  - 文字：使用這台電腦安裝的字型繪製，因此在另一台電腦上，像素可能不同。
  - 其中的圖片：內嵌在檔案中的圖片，以及連結到同一資料夾或其子資料夾中檔案的圖片都會畫出。不會讀取其他位置的
    連結，也不會從網路下載。未畫出的圖片會列在訊息中。
  - 不會畫出：指令碼、動畫，以及圖中的 HTML。
- **檢視：** 兩張或三張影像可並排、疊合、滑動分隔線、閃爍與差異檢視。「對齊移動的列」會對齊兩張寬度相同
  影像中的列。
- **命令列：** `--cli` 會依「選項 → 影像 / 二進位」中的門檻與其他設定，列出不同的像素數，以及每個區域的大小與
  位置。大小不同的影像在命令列上一律視為不同。像素相同而位元組不同的檔案視為相同，
  並顯示附註，因為只比較下一項所述的內容。若要比較位元組，請使用 `-t binary`。
- **比較的內容：** 以每個色版 8 位元比較像素，因此 16 位元影像中更細微的差異不會顯示。只讀取動畫的第一個影格、
  TIFF 檔案的第一頁與圖示中最大的圖片。不讀取檔案的中繼資料，也不套用 EXIF 的旋轉方向。
- **大小：** 不論格式，影像都會整張讀取，每個像素占用 4 位元組的記憶體。以檔案本身的像素格式計算超過
  512 MB 的影像會被拒絕，例如每個色版 8 位元、1.78 億像素的彩色影像。兩張 1 億像素的影像約需 900 MB（0.9.13）。
  邊長超過 4,096 像素的影像會分成小塊繪製，因此長度可以超過顯示卡的上限。
- **編輯：** 將目前的差異或某個區域複製到另一側，然後儲存。儲存時會依副檔名所指的格式重新編碼整張影像，每個色版
  8 位元，且只保留讀取到的那個影格、頁面或圖片。只有 JPEG 檔案會保留部分中繼資料：

  | 格式 | 儲存 |
  |---|---|
  | `.png`、`.bmp`、`.tif`、`.tiff`、`.webp`、`.tga` | 不失真 |
  | `.gif` | 最多 256 色 |
  | `.ico` | 最大 256 × 256 像素；更大的影像會被拒絕 |
  | `.pnm`、`.ppm`、`.pgm`、`.pbm` | 不失真，維持原本的 Netpbm 種類，以及純文字或二進位形式（`P1` 到 `P7`）。將灰階或彩色區域複製到點陣圖，或將彩色區域複製到灰階圖時，檔案會改為能容納這些顏色的種類，名稱不變 |
  | `.jpg`、`.jpeg` | 略微失真，使用檔案原本的品質（至少 75）。保留色彩描述檔與 EXIF 資料，例如旋轉方向；EXIF 資料中的小預覽圖不會重新繪製。CMYK 檔案會變成 RGB |

  JPEG 檔案，以及 PAM 以外的 Netpbm 檔案都沒有透明度：透明的部分會變成白色。儲存後的 JPEG 檔案中，每個像素都可能與
  先前略有不同；調整「色彩距離門檻」即可在比較時忽略這些差異。

- **報告：** 無。
- **指南：** [比較影像](user-guide.zh-TW.adoc#image-comparison)。

## 壓縮檔

壓縮檔會以資料夾開啟。可以寫回的格式如下：

| 格式 | 副檔名 | 寫回 |
|---|---|---|
| ZIP 與 ZIP 類 | `.zip`、`.jar`、`.war`、`.ear`、`.aar`、`.epub`、`.nupkg`、`.vsix`、`.whl`、`.xws` | 可以 |
| ZIP 類文件 | `.docx`、`.xlsx`、`.pptx`、`.odt`、`.ods`、`.odp` | 未[擷取](#文件活頁簿與簡報)時可以 |
| 已簽署的套件 | `.apk`、`.ipa`、`.appx`、`.msix`、`.crx`、`.xpi`，以及含有簽章的任何 ZIP（已簽署的 JAR、NuGet、VSIX 或 wheel 套件，或已簽署的 Office、OpenDocument 或 EPUB 檔案） | 不行：任何變更都會使簽章失效 |
| TAR | `.tar`、`.tar.gz`、`.tgz`、`.tar.bz2`、`.tbz2`、`.tbz`、`.tar.xz`、`.txz`、`.tar.zst`、`.tzst` | 可以 |
| 7z | `.7z` | 可以 |
| RAR | `.rar`（至 RAR 7，包括固實壓縮檔） | 不行：UnRAR 的授權禁止寫入 RAR |

- **偵測：** 依名稱判斷；改過名稱的 ZIP 或以 gzip 壓縮的 TAR 也會依內容辨識。只依內容辨識的壓縮檔為唯讀。
- **密碼：** ZIP（ZipCrypto 與 WinZip AES）、7z 與 RAR。寫回的壓縮檔會以相同密碼維持加密。在命令列上，
  可由 `OXIDEMERGE_ARCHIVE_PASSWORD` 提供密碼。
- **巢狀：** 壓縮檔中的壓縮檔也會解開；只有在外層的每個壓縮檔都能寫回時，內層才能寫回。
- **限制：** 解開後最多 8 GiB、500,000 個項目。不支援分割成多個部分的壓縮檔（`.zip.001`、`.7z.001`、
  `.part1.rar`）。含有兩個同名項目的 ZIP 為唯讀。
- **合併：** 三個壓縮檔的合併方式與三個資料夾相同，結果在儲存時寫入中間的壓縮檔。使用 `-o`
  的合併不會寫入結果。
- **指南：** [壓縮檔](user-guide.zh-TW.adoc#archives)、[儲存壓縮檔](user-guide.zh-TW.adoc#archives-saving)
  與[唯讀壓縮檔](user-guide.zh-TW.adoc#archives-read-only)。

## 網頁

- **偵測：** `http://` 與 `https://` 網址、本機 `.html` 與 `.htm` 檔案，或選擇「比較方式 → 網頁」
  （`-t web`）。可比較兩個或三個網頁。
- **模式：** 「格式化」（預設：每個網頁轉為 Markdown 後以格式化顯示）、「文字」（可見的文字）、
  「HTML 原始碼」與「資源樹」（下載的檔案，以資料夾比較）。
- **不支援：** 不執行指令碼，因此看不到指令碼加入的內容；不支援 Cookie 與登入；框架中的內容不列入比較。
  位於本機或私人網路的網頁會加註提示。
- **限制：** 每個網頁 50 MiB、每個資源 20 MiB、最多 400 個資源，逾時 30 秒。
- **編輯：** 唯讀。
- **指南：** [比較網頁](user-guide.zh-TW.adoc#web-comparison)。

## 各比較類型的報告

| 比較 | 報告格式 |
|---|---|
| 文字：文字、表格、結構化資料、文件、筆記本與 ELF 程式（以文字比較） | HTML、HTML 投影片、PDF、XML；修補檔 |
| 資料夾：資料夾與壓縮檔 | HTML（可附上各檔案的差異）、PDF、XML、CSV、純文字；修補檔 |
| 網頁 | 在視窗中，「文字」與「HTML 原始碼」模式比照文字，「資源樹」比照資料夾，「格式化」沒有報告；在命令列上比照文字 |
| 分析：`--semantic` 與其他分析 | JSON、HTML 或 XML 分析報告；兩個 JSON 檔案另可輸出 JSON Patch 與 JSON Merge Patch |
| 分段比較的兩個檔案（文字或二進位） | HTML、JSON；文字另有修補檔 |
| 無：其他二進位檔、影像 | `--cli` 會列出不同的位元組範圍，或影像中不同的區域，最多 100 個 |

請參閱[報告](user-guide.zh-TW.adoc#reports)與[分析指令](user-guide.zh-TW.adoc#analysis-command-line)。

## 需要外掛程式的格式

下列格式沒有內建讀取器。[解譯器外掛程式](user-guide.zh-TW.adoc#unpackers)可以透過您自行安裝的程式，
將它們轉換為文字：

- 舊版 Word `.doc`、Excel `.xls` 與 PowerPoint `.ppt`、OpenDocument 簡報 `.odp`，以及 Apache Tika
  能讀取的其他格式（預設停用的「Apache Tika」預設組）。
- 以您自己的轉換器（「pdftotext」與「Pandoc」預設組）取代內建讀取器來讀取 PDF 或 Word 檔案。

沒有外掛程式時，`.odp` 會以 ZIP [壓縮檔](#壓縮檔)開啟，舊版 Office 檔案通常會以[二進位檔](#二進位檔)開啟。

## 可試用的範例

[`samples`](../samples/README.md)（英文）中每一類格式都有一組小檔案。請在視窗中開啟兩個檔案，或在命令列上
指定兩個路徑。Windows 與 macOS 程式會以位元組開啟，連結對應檔會以文字開啟；`--firmware` 會依區段與符號比較它們。

| 檔案 | 左側與右側範例 | 開啟方式 |
|---|---|---|
| 原始碼 | `left/src/inventory.py`、`right/src/inventory.py` | 文字 |
| CSV | `tables/orders-left.csv`、`tables/orders-right.csv` | 表格 |
| TSV | `left/data/measurements.tsv`、`right/data/measurements.tsv` | 表格 |
| JSON | `left/config/app.json`、`right/config/app.json` | 文字 |
| JSON Lines | `left/formats/events.jsonl`、`right/formats/events.jsonl` | 文字 |
| XML | `xml/catalog-left.xml`、`xml/catalog-right.xml` | 文字 |
| SVG | `left/formats/gauge.svg`、`right/formats/gauge.svg` | 文字 |
| TOML | `left/config/service.toml`、`right/config/service.toml` | 文字 |
| YAML | `left/config/deploy.yaml`、`right/config/deploy.yaml` | 文字 |
| Word | `left/docs/report.docx`、`right/docs/report.docx` | 格式化 |
| PDF | `left/docs/report.pdf`、`right/docs/report.pdf` | 格式化 |
| OpenDocument 文件 | `left/formats/notes.odt`、`right/formats/notes.odt` | 文字 |
| RTF | `left/formats/letter.rtf`、`right/formats/letter.rtf` | 文字 |
| Excel | `left/docs/budget.xlsx`、`right/docs/budget.xlsx` | 表格 |
| OpenDocument 試算表 | `left/formats/stock.ods`、`right/formats/stock.ods` | 表格 |
| PowerPoint | `left/docs/slides.pptx`、`right/docs/slides.pptx` | 格式化 |
| Jupyter 筆記本 | `left/docs/report.ipynb`、`right/docs/report.ipynb` | 文字 |
| ELF 程式 | `left/prog/prog.elf`、`right/prog/prog.elf` | 文字 |
| Windows 程式（PE） | `left/programs/units.exe`、`right/programs/units.exe` | 十六進位 |
| Windows 目的檔（COFF） | `left/programs/units.obj`、`right/programs/units.obj` | 十六進位 |
| macOS 程式（Mach-O） | `left/programs/units`、`right/programs/units` | 十六進位 |
| GNU ld 的連結對應檔 | `left/firmware/board.map`、`right/firmware/board.map` | 文字 |
| LLVM lld 的連結對應檔 | `left/firmware/board-lld.map`、`right/firmware/board-lld.map` | 文字 |
| 二進位檔 | `left/bin/firmware.bin`、`right/bin/firmware.bin` | 十六進位 |
| PNG | `left/images/chart.png`、`right/images/chart.png` | 影像 |
| JPEG | `left/formats/gauge.jpg`、`right/formats/gauge.jpg` | 影像 |
| GIF | `left/formats/gauge.gif`、`right/formats/gauge.gif` | 影像 |
| BMP | `left/formats/gauge.bmp`、`right/formats/gauge.bmp` | 影像 |
| ICO | `left/formats/gauge.ico`、`right/formats/gauge.ico` | 影像 |
| TIFF | `left/formats/gauge.tif`、`right/formats/gauge.tif` | 影像 |
| WebP | `left/formats/gauge.webp`、`right/formats/gauge.webp` | 影像 |
| TGA | `left/formats/gauge.tga`、`right/formats/gauge.tga` | 影像 |
| Netpbm，彩色 | `left/images/gradient.ppm`、`right/images/gradient.ppm` | 影像 |
| Netpbm，灰階 | `left/formats/gauge.pgm`、`right/formats/gauge.pgm` | 影像 |
| ZIP | `left/archives/bundle.zip`、`right/archives/bundle.zip` | 資料夾 |
| 密碼為 `sample` 的 ZIP | `left/formats/locked.zip`、`right/formats/locked.zip` | 資料夾 |
| TAR | `left/formats/bundle.tar`、`right/formats/bundle.tar` | 資料夾 |
| 以 gzip 壓縮的 TAR | `left/formats/bundle.tar.gz`、`right/formats/bundle.tar.gz` | 資料夾 |
| 以 bzip2 壓縮的 TAR | `left/formats/bundle.tar.bz2`、`right/formats/bundle.tar.bz2` | 資料夾 |
| 以 xz 壓縮的 TAR | `left/formats/bundle.tar.xz`、`right/formats/bundle.tar.xz` | 資料夾 |
| 以 Zstandard 壓縮的 TAR | `left/formats/bundle.tar.zst`、`right/formats/bundle.tar.zst` | 資料夾 |
| 7z | `left/formats/bundle.7z`、`right/formats/bundle.7z` | 資料夾 |
| RAR | `left/archives/bundle.rar`、`right/archives/bundle.rar` | 資料夾 |
| 網頁 | `web/left.html`、`web/right.html` | 網頁 |

## 本頁資料來源

維護者更新本頁時，上述內容的依據如下：

| 主題 | 來源 |
|---|---|
| 比較類型的判斷順序 | `src/ui/app.rs`（`try_open`）、`src/main.rs`（`-t`、主控台比較） |
| 擷取的格式 | `src/core/extract/mod.rs`（`EXTENSIONS` 與各項限制）、`src/core/extract/pdf.rs` |
| 「格式化」檢視 | `src/ui/text_view.rs`（`formatted_kind`） |
| 表格 | `src/core/table.rs`、`src/core/table_match.rs` |
| 結構化資料 | `src/core/prettify.rs`（`JSON_EXTS`、`XML_EXTS`）、`src/core/semantic.rs`、`src/core/semantic/` |
| 二進位檔 | `src/core/text.rs`（二進位偵測）、`src/core/binary.rs` |
| 影像 | `src/core/text.rs`（`IMAGE_EXTS`）、`src/ui/image_view.rs` |
| 壓縮檔 | `src/core/archive.rs`（`ZIP_EXTS`、`SUFFIXES`、`SIGNED_EXTS`、`writable`、`LIMITS`） |
| 網頁 | `src/core/web.rs`、`src/core/web_markdown.rs` |
| 外掛程式 | `src/core/unpacker.rs`（預設組） |

其中任何一項變更時，請同時更新本頁與[英文版](supported-formats.md)。`src/i18n.rs` 與
`src/ui/format_tests.rs` 中的測試會將副檔名、範例、各影像格式的儲存方式，以及 `-o` 的開啟方式與程式比對；
其餘內容請自行重新核對。
