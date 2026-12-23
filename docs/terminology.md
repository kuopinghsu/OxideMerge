# Terminology / 用語對照

English and Traditional Chinese (Taiwan) terms used in the interface (`lang/en.json`,
`lang/zh-TW.json`) and in the documents. When a document names a menu command, button or option,
it uses the label from the language file word for word. This table is for the words in the
running text around those labels. When the interface and this table disagree, the interface wins:
fix this table, or fix the language file in the same change.

本表列出介面（`lang/en.json`、`lang/zh-TW.json`）與文件使用的英文與臺灣繁體中文用語。文件提到選單指令、
按鈕或選項時，一律照抄語言檔中的標籤；本表用於標籤以外的敘述文字。介面與本表不一致時，以介面為準，
並在同一次變更中修正本表或語言檔。

Command-line options, paths, file formats, JSON keys, environment variables and code stay as
they are in both languages. 命令列選項、路徑、檔案格式、JSON 鍵、環境變數與程式碼在兩種語言中都保持原樣。

## Comparing and merging / 比較與合併

| English | 繁體中文 | Notes / 說明 |
|---|---|---|
| compare, comparison | 比較 | A tab that compares files or folders is a 比較. 比較檔案或資料夾的分頁稱為「比較」。 |
| difference | 差異 | |
| diff block (hunk) | 差異區塊 | *Hunk review* is 差異區塊審閱. |
| Outline | 大綱 | The panel that lists the differences. 列出差異的面板。 |
| Change inspector | 變更檢查器 | The panel about the selected difference. 說明所選差異的面板。 |
| pane | 窗格 | The left, middle and right areas of a comparison. 比較中的左、中、右區域。 |
| panel, side panel | 面板、側邊面板 | A panel opens beside or below the panes. 開在窗格旁或下方的區域。 |
| tab | 分頁 | A sheet tab of a workbook is 索引標籤. 活頁簿的工作表標籤稱為「索引標籤」。 |
| merge | 合併 | |
| merge result | 合併結果 | |
| draft | 草稿 | A merge saved with work left to do. 仍有未完成項目的合併。 |
| finalize (a merge) | 完成（合併） | *Finalize merge* is 「完成合併」; the bar then says 「已完成」. |
| conflict | 衝突 | |
| resolve, resolved | 解決、已解決 | *Mark as resolved* is 「標記為已解決」. |
| base | 基底 | The common original of a three-way comparison. 三方比較中的共同原始版本。 |
| common ancestor (folder sync) | 共同基準 | The folder a two-way sync compares both sides with. 雙向同步用來比較兩側的資料夾。 |
| review | 審閱 | Not 審查. 不用「審查」。 |
| workspace | 工作區 | Saved sets of tabs, and the review workspace (審閱工作區). 已儲存的分頁組合，以及審閱工作區。 |
| baseline | 基準 | *Release summary / Compare baselines* is 「版本摘要／比較基準」. |
| highlight | 醒目提示、標示 | 醒目提示 for colored text; 標示 for marking in general. |
| compare rules | 比較規則 | |
| profile (semantic, table) | 設定檔 | *Semantic profile* is 語意設定檔, *table profile* 表格設定檔. |
| schema (JSON Schema) | 結構描述 | The name JSON Schema stays as it is. 名稱 JSON Schema 不翻譯。 |
| policy | 原則 | *Check a policy* is 檢查原則. |
| tolerance | 容許誤差 | 容差 in the names of the feature comparison. 功能比較的列名使用「容差」。 |
| filter | 篩選器 | |
| unpacker | 解譯器 | Set under 「選項 → 外掛程式」. |
| plugin | 外掛程式 | Not 外掛 alone in a label. 標籤中不單用「外掛」。 |
| regular expression | 規則運算式 | |
| default; preset | 預設；預設集 | *Defaults* (no option changed) is 「預設」; the *Presets* submenu is 「預設集」. |

## Files and saving / 檔案與儲存

| English | 繁體中文 | Notes / 說明 |
|---|---|---|
| file | 檔案 | |
| folder | 資料夾 | 目錄 only in fixed terms: 根目錄 (root), 目錄清單 (directory listing), 工作目錄 (Mercurial working directory). |
| document | 文件 | Word documents and similar files, not files in general. 指 Word 文件等，不泛指檔案。 |
| read-only | 唯讀 | |
| encoding | 編碼 | |
| line endings | 換行字元 | 行尾 is acceptable in running text for "end of a line". 敘述「行的結尾」時可用「行尾」。 |
| settings; options | 設定；選項 | *Options* is the dialog 「選項」. |
| layout | 配置 | As in 分頁配置 and KDE Plasma 色彩配置. |
| backup (`.bak`) | 備份 | |
| snapshot | 快照 | |
| journal | 日誌 | |
| undo | 復原 | The *Undo* command. |
| recover | 復原 | *Recover* in *Operation History*. |
| restore | 還原 | *Restore selected* is 「還原所選」; *Reset to defaults* is 「還原預設值」 everywhere. |
| discard | 捨棄 | |
| Operation History | 操作紀錄 | |

## Version control / 版本控制

| English | 繁體中文 | Notes / 說明 |
|---|---|---|
| revision | 修訂版本 | 修訂版號 for a revision number (Subversion, Perforce file revisions). 修訂版號指修訂編號。 |
| commit (noun and verb) | 提交 | A parent commit is 父提交. |
| branch | 分支 | |
| tag | 標籤 | |
| repository | 儲存庫 | |
| working copy | 工作複本 | Not 工作副本. 不用「工作副本」。 |
| changeset (Mercurial) | 變更集 | |
| changelist (Perforce) | 變更清單 | |
| client workspace (Perforce) | 用戶端 | Perforce's own term, as P4V shows it. 依 P4V 的用語。 |

## Synchronizing and servers / 同步與伺服器

| English | 繁體中文 | Notes / 說明 |
|---|---|---|
| synchronize, sync | 同步 | |
| mirror | 鏡像 | |
| update (sync mode) | 更新 | |
| two-way sync | 雙向同步 | |
| source; destination | 來源；目的地 | |
| server | 伺服器 | |
| server path | 伺服器路徑 | The path of a file or folder on the server, as the connection dialog names it. 連線對話框中的欄位名稱。 |
| host; port; user name | 主機；連接埠；使用者名稱 | |
| sign in | 登入 | |
| host key | 主機金鑰 | |
| fingerprint | 指紋 | |
| certificate | 憑證 | |

## Command line and automation / 命令列與自動化

| English | 繁體中文 | Notes / 說明 |
|---|---|---|
| command line | 命令列 | Not 指令列. 不用「指令列」。 |
| command palette | 命令面板 | |
| script | 指令碼 | |
| exit code | 結束代碼 | |
| job | 工作 | `.oxjob` files. |
| project | 專案 | `.oxmproj` files. |
| report | 報告 | |
| patch | 修補檔 | |
