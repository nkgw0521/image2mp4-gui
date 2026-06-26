import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";

type SortMode = "name" | "mtime" | "ctime";
type Codec = "mpeg4" | "libx264";

type ProgressPayload = {
  phase: string;
  current: number;
  total: number;
  percent: number;
  message: string;
  eta_seconds?: number | null;
  elapsed_seconds?: number | null;
};

type EncodeResult = {
  output_path: string;
  frames: number;
  width: number;
  height: number;
  elapsed_seconds?: number | null;
};

function fileNameFromDir(path: string): string {
  const normalized = path.replace(/\\/g, "/").replace(/\/+$/, "");
  const name = normalized.split("/").pop() || "output";
  return `${name}.mp4`;
}

function joinPath(dir: string, file: string): string {
  if (!dir) return file;
  const sep = dir.includes("\\") ? "\\" : "/";
  return dir.replace(/[\\/]+$/, "") + sep + file;
}

function dirname(path: string): string {
  const idx = Math.max(path.lastIndexOf("\\"), path.lastIndexOf("/"));
  return idx >= 0 ? path.slice(0, idx) : path;
}

function basename(path: string): string {
  const normalized = path.replace(/\\/g, "/").replace(/\/+$/, "");
  return normalized.split("/").pop() || path;
}

function shortenPath(path: string, max = 72): string {
  if (!path || path.length <= max) return path;
  const base = basename(path);
  const headLen = Math.max(16, max - base.length - 6);
  return `${path.slice(0, headLen)}...${base}`;
}

function formatDuration(value?: number | null): string {
  if (value == null || value < 0 || Number.isNaN(value)) return "-";
  const s = Math.round(value);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  if (h > 0) return `${h}時間${m}分${r}秒`;
  if (m > 0) return `${m}分${r}秒`;
  return `${r}秒`;
}

export default function App() {
  const [ffmpegPath, setFfmpegPath] = useState(() => localStorage.getItem("ffmpegPath") || "ffmpeg");
  const [inputDir, setInputDir] = useState(() => localStorage.getItem("inputDir") || "");
  const [outputPath, setOutputPath] = useState(() => localStorage.getItem("outputPath") || "");
  const [outputEdited, setOutputEdited] = useState(() => Boolean(localStorage.getItem("outputPath")));
  const [fps, setFps] = useState(() => Number(localStorage.getItem("fps") || "30"));
  const [sort, setSort] = useState<SortMode>(() => (localStorage.getItem("sort") as SortMode) || "name");
  const [codec, setCodec] = useState<Codec>(() => (localStorage.getItem("codec") as Codec) || "mpeg4");
  const [quality, setQuality] = useState(() => Number(localStorage.getItem("quality") || "3"));
  const [running, setRunning] = useState(false);
  const [error, setError] = useState("");
  const [ffmpegInfo, setFfmpegInfo] = useState("");
  const [result, setResult] = useState<EncodeResult | null>(null);
  const [progress, setProgress] = useState<ProgressPayload>({
    phase: "idle",
    current: 0,
    total: 0,
    percent: 0,
    message: "待機中",
    eta_seconds: null,
    elapsed_seconds: null
  });

  const etaText = useMemo(() => formatDuration(progress.eta_seconds), [progress.eta_seconds]);
  const elapsedText = useMemo(() => {
    const elapsed = result?.elapsed_seconds ?? progress.elapsed_seconds;
    return formatDuration(elapsed);
  }, [progress.elapsed_seconds, result?.elapsed_seconds]);

  useEffect(() => {
    const unlistenPromise = listen<ProgressPayload>("encode-progress", (event) => {
      setProgress(event.payload);
    });

    return () => {
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, []);

  useEffect(() => localStorage.setItem("ffmpegPath", ffmpegPath), [ffmpegPath]);
  useEffect(() => localStorage.setItem("inputDir", inputDir), [inputDir]);
  useEffect(() => localStorage.setItem("outputPath", outputPath), [outputPath]);
  useEffect(() => localStorage.setItem("fps", String(fps)), [fps]);
  useEffect(() => localStorage.setItem("sort", sort), [sort]);
  useEffect(() => localStorage.setItem("codec", codec), [codec]);
  useEffect(() => localStorage.setItem("quality", String(quality)), [quality]);

  function applyInputDir(path: string) {
    setInputDir(path);
    if (!outputEdited || !outputPath) {
      setOutputPath(joinPath(path, fileNameFromDir(path)));
    }
  }

  async function browseInput() {
    const selected = await open({ directory: true, multiple: false, title: "画像フォルダを選択" });
    if (typeof selected === "string") applyInputDir(selected);
  }

  async function browseOutput() {
    const selected = await save({
      title: "出力MP4を保存",
      defaultPath: outputPath || (inputDir ? joinPath(inputDir, fileNameFromDir(inputDir)) : "output.mp4"),
      filters: [{ name: "MP4 Video", extensions: ["mp4"] }]
    });
    if (typeof selected === "string") { setOutputPath(selected); setOutputEdited(true); }
  }

  async function browseFfmpeg() {
    const selected = await open({
      directory: false,
      multiple: false,
      title: "ffmpeg実行ファイルを選択",
      filters: [{ name: "ffmpeg", extensions: ["exe", ""] }]
    });
    if (typeof selected === "string") setFfmpegPath(selected);
  }

  async function checkFfmpeg() {
    setError("");
    setFfmpegInfo("確認中...");
    try {
      const info = await invoke<string>("probe_ffmpeg", { ffmpegPath });
      setFfmpegInfo(info);
    } catch (e) {
      setFfmpegInfo("");
      setError(String(e));
    }
  }

  async function startEncode() {
    setError("");
    setResult(null);
    if (!inputDir) { setError("入力フォルダを指定してください。"); return; }
    if (!outputPath) { setError("出力ファイルを指定してください。"); return; }
    if (!Number.isInteger(fps) || fps < 1 || fps > 240) { setError("FPSは1〜240の整数で指定してください。"); return; }
    if (quality < 1 || quality > 31) { setError("品質は1〜31で指定してください。小さいほど高画質です。"); return; }

    setRunning(true);
    setProgress({ phase: "start", current: 0, total: 0, percent: 0, message: "開始中", eta_seconds: null, elapsed_seconds: 0 });
    try {
      const res = await invoke<EncodeResult>("encode_images_to_mp4", {
        request: { ffmpeg_path: ffmpegPath, input_dir: inputDir, output_path: outputPath, fps, sort, codec, quality }
      });
      setResult(res);
    } catch (e) {
      setError(String(e));
    } finally {
      setRunning(false);
    }
  }

  async function cancelEncode() {
    await invoke("cancel_encode");
  }

  function openOutput() {
    if (result?.output_path) invoke("open_output_file", { path: result.output_path }).catch((e) => setError(String(e)));
  }

  function openOutputFolder() {
    const target = result?.output_path ? dirname(result.output_path) : outputPath ? dirname(outputPath) : inputDir;
    if (target) invoke("open_output_folder", { path: target }).catch((e) => setError(String(e)));
  }

  const complete = progress.phase === "done" || !!result;

  return (
    <main className="container">
      <header className="app-header">
        <div>
          <h1>Image2MP4</h1>
          <p className="note">画像フォルダからMP4動画を生成します。FFmpeg・出力先・FPS・並び順・品質を指定できます。</p>
        </div>
      </header>

      <section className="drop-zone">
        変換する画像フォルダを参照ボタンから選択してください。
      </section>

      <section className="form">
        <label>FFmpeg実行ファイル
          <div className="row ffmpeg-row">
            <input className="path-input" title={ffmpegPath} value={ffmpegPath} onChange={(e) => setFfmpegPath(e.target.value)} disabled={running} />
            <button onClick={browseFfmpeg} disabled={running}>参照</button>
            <button onClick={checkFfmpeg} disabled={running}>確認</button>
          </div>
          {ffmpegInfo && <div className="small-ok">{ffmpegInfo}</div>}
        </label>

        <label>入力フォルダ
          <div className="row"><input className="path-input" title={inputDir} value={inputDir} onChange={(e) => applyInputDir(e.target.value)} disabled={running} /><button onClick={browseInput} disabled={running}>参照</button></div>
        </label>

        <label>出力ファイル
          <div className="row"><input className="path-input" title={outputPath} value={outputPath} onChange={(e) => { setOutputPath(e.target.value); setOutputEdited(true); }} disabled={running} /><button onClick={browseOutput} disabled={running}>参照</button></div>
        </label>

        <div className="grid two-by-two">
          <label>並び順
            <select value={sort} onChange={(e) => setSort(e.target.value as SortMode)} disabled={running}>
              <option value="name">ファイル名</option>
              <option value="mtime">更新日時</option>
              <option value="ctime">作成日時（Windows）</option>
            </select>
          </label>
          <label>FPS
            <input list="fps-options" type="number" min={1} max={240} value={fps} onChange={(e) => setFps(Number(e.target.value))} disabled={running} />
            <datalist id="fps-options"><option value="2" /><option value="24" /><option value="25" /><option value="30" /><option value="50" /><option value="60" /></datalist>
          </label>
          <label>コーデック
            <select value={codec} onChange={(e) => setCodec(e.target.value as Codec)} disabled={running}>
              <option value="mpeg4">MP4V相当 / mpeg4</option>
              <option value="libx264">H.264 / libx264</option>
            </select>
          </label>
          <label>品質
            <select value={quality} onChange={(e) => setQuality(Number(e.target.value))} disabled={running}>
              <option value="1">1（最高画質）</option>
              <option value="2">2</option>
              <option value="3">3（推奨）</option>
              <option value="4">4</option>
              <option value="5">5（高速）</option>
            </select>
          </label>
        </div>

        <div className="actions">
          <button className="primary" onClick={startEncode} disabled={running}>{running ? "変換中..." : "変換開始"}</button>
          {running && <button onClick={cancelEncode}>キャンセル</button>}
        </div>
      </section>

      <section className="progress-box compact-progress">
        <div className="progress-header"><span>{complete ? "完了" : progress.message}</span><span>{progress.percent.toFixed(1)}%</span></div>
        <progress value={progress.percent} max={100}></progress>
        <div className="progress-meta">
          <span>{progress.current} / {progress.total}</span>
          {!complete && <span>ETA: {etaText}</span>}
          <span>{complete ? `変換時間: ${elapsedText}` : `経過: ${elapsedText}`}</span>
        </div>
      </section>

      {result && <section className="result compact-result">
        <div className="result-main">
          <h2>✓ 完了</h2>
          <p className="result-label">出力</p>
          <p className="result-path" title={result.output_path}>{shortenPath(result.output_path)}</p>
          <p>{result.frames} frames / {result.width}x{result.height} / 変換時間: {formatDuration(result.elapsed_seconds)}</p>
        </div>
        <div className="result-actions">
          <button className="primary" onClick={openOutput}>再生</button>
          <button onClick={openOutputFolder}>フォルダを開く</button>
        </div>
      </section>}

      {error && <section className="error"><h2>エラー</h2><pre>{error}</pre></section>}
    </main>
  );
}
