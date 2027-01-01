# 第三方元件與開源授權聲明（Third-Party Notices）

本專案整合或參考以下開源專案與外部工具；各項元件之版權與授權歸其原著作權人所有。

---

## 1. Google Spatial Media Metadata Injector

- **專案名稱**：`google/spatial-media`
- **來源網址**：https://github.com/google/spatial-media
- **授權條款**：Apache License, Version 2.0
- **用途說明**：用於為拼接完成的全景 MP4 影片注入符合 YouTube 360° 規範的球面空間媒體中繼資料（Spherical / `equirectangular`）。本專案僅啟用單鏡頭球面標籤（Spherical），不寫入立體 3D（Stereo 3D）與 Apple VR 專屬標籤。
- **授權全文**：https://github.com/google/spatial-media/blob/master/LICENSE

### Apache License 2.0 摘要聲明

```
Licensed under the Apache License, Version 2.0 (the "License");
you may not use this file except in compliance with the License.
You may obtain a copy of the License at

    http://www.apache.org/licenses/LICENSE-2.0

Unless required by applicable law or agreed to in writing, software
distributed under the License is distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
See the License for the specific language governing permissions and
limitations under the License.
```

> 若本專案未來內嵌或修改 `google/spatial-media` 的任何原始碼檔案，將於該檔案標頭保留原始版權聲明，並在此處明列異動摘要。

---

## 2. 外部相依工具（非本專案內嵌，由使用者自行安裝）

- **Insta360 MediaSDK (`MediaSDKTest.exe`)**：專有授權，需由使用者自行向 Insta360 申請下載，本儲存庫不含任何 SDK 執行檔、函式庫或模型檔。
- **FFmpeg / ffprobe**：由使用者自行安裝（例如透過 WinGet `Gyan.FFmpeg`），用於讀取原始素材規格與驗證輸出檔。
- **ExifTool**（選用）：由使用者自行安裝，用於讀取與補寫照片／影片之相機中繼資料（型號、光圈、建立時間與 GPano XMP 全景標籤）。
