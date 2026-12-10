import { useEffect, useRef, useState, type ReactNode } from "react";
import stageIcon from "../../../assets/app-icons/stage.svg";
import studioIcon from "../../../assets/app-icons/studio.svg";
import logo from "../../../assets/logo-transparent.svg";
import editorIcon from "../../../crates/catchlight-editor/macos/AppIcon.svg";
import { HeroStage } from "./hero-stage.js";
import { MakingOf } from "./making-of.js";

const REPO = "https://github.com/hyperlogue/catchlight";
const DISCUSSIONS = `${REPO}/discussions`;
const RELEASES = `${REPO}/releases/latest`;
// Release assets carry no version, so these always name the newest build.
const LATEST = `${RELEASES}/download`;
const build = (target: string, extension: string) => `${LATEST}/catchlight-editor-${target}${extension}`;
const DOWNLOADS = {
  macArm: build("aarch64-apple-darwin", ".dmg"),
  macIntel: build("x86_64-apple-darwin", ".dmg"),
  windows: build("x86_64-pc-windows-msvc", ".zip"),
  linuxX86: build("x86_64-unknown-linux-gnu", ".tar.gz"),
  linuxArm: build("aarch64-unknown-linux-gnu", ".tar.gz"),
};
const INSTALL = {
  windows: `irm ${LATEST}/install.ps1 | iex`,
  linux: `curl -fsSL ${LATEST}/install.sh | sh`,
  npm: "npm install -g @catchlight/editor @catchlight/editor-cli",
};
const MACOS = "macOS 11 or later";
const GITHUB_MARK = "M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z";

type Os = "mac" | "windows" | "linux";
type Arch = "arm" | "x86";
interface Platform { os?: Os; arch?: Arch }

// User-Agent Client Hints, which only Chromium browsers offer.
interface UserAgentData {
  platform: string;
  mobile: boolean;
  getHighEntropyValues(hints: string[]): Promise<{ architecture?: string }>;
}
const userAgentData = () => (navigator as Navigator & { userAgentData?: UserAgentData }).userAgentData;

function guessPlatform(): Platform {
  const agent = navigator.userAgent;
  const data = userAgentData();
  if (data?.mobile || /Android|iPhone|iPad|iPod|CrOS/.test(agent)) return {};
  const name = data?.platform || agent;
  // iPadOS asks for desktop pages as a Mac; touch gives it away. Every Mac
  // browser names Intel in its User-Agent, so only client hints tell the chip.
  if (/Mac/i.test(name)) return navigator.maxTouchPoints > 1 ? {} : { os: "mac" };
  if (/Win/i.test(name)) return { os: "windows" };
  // Chromium names x86_64 on every Linux; client hints correct it.
  if (/Linux/i.test(name)) return { os: "linux", arch: /aarch64|arm64/i.test(agent) ? "arm" : "x86" };
  return {};
}

function usePlatform(): Platform {
  const [platform, setPlatform] = useState(guessPlatform);
  useEffect(() => {
    let live = true;
    userAgentData()?.getHighEntropyValues(["architecture"]).then(({ architecture }) => {
      if (live && (architecture === "arm" || architecture === "x86")) {
        setPlatform(guess => guess.os ? { ...guess, arch: architecture } : guess);
      }
    }, () => {});
    return () => { live = false; };
  }, []);
  return platform;
}

type Target = keyof typeof DOWNLOADS;
const TARGETS: { value: Target; label: string; note: string }[] = [
  { value: "macArm", label: "macOS · Apple silicon", note: `For Apple silicon Macs, ${MACOS}` },
  { value: "macIntel", label: "macOS · Intel", note: `For Intel Macs, ${MACOS}` },
  { value: "windows", label: "Windows · x64", note: "For Windows on x64" },
  { value: "linuxX86", label: "Linux · x86_64", note: "For Linux on x86_64" },
  { value: "linuxArm", label: "Linux · ARM64", note: "For Linux on ARM64" },
];

// A Mac whose chip the browser hides gets Apple silicon, which most Macs sold
// today carry; the platform menu offers Intel.
function detectedTarget({ os, arch }: Platform): Target | undefined {
  switch (os) {
    case "mac": return arch === "x86" ? "macIntel" : "macArm";
    case "windows": return "windows";
    case "linux": return arch === "arm" ? "linuxArm" : "linuxX86";
    default: return undefined;
  }
}

function HeroDownload({ platform }: { platform: Platform }) {
  const [chosen, setChosen] = useState<Target>();
  const target = chosen ?? detectedTarget(platform);
  const note = TARGETS.find(({ value }) => value === target)?.note ?? "For macOS, Windows, and Linux";
  return (
    <>
      <div className="home-actions">
        <a className="home-button primary large" href={target ? DOWNLOADS[target] : "#download"}>
          Download Catchlight Editor
        </a>
        <a className="home-button secondary large" href="?demo=editor">Live demo</a>
      </div>
      <div className="home-platform">
        <label htmlFor="home-platform">Platform</label>
        <select id="home-platform" value={target ?? ""} onChange={event => setChosen(event.target.value as Target)}>
          {!target && <option value="" disabled>Choose your platform</option>}
          {TARGETS.map(({ value, label }) => <option key={value} value={value}>{label}</option>)}
        </select>
      </div>
      <p className="home-note">{note} · <a href="#download">All downloads</a> · <a href={REPO}>Source on GitHub</a></p>
    </>
  );
}

function useStars(): number | undefined {
  const [stars, setStars] = useState<number>();
  useEffect(() => {
    let live = true;
    fetch("https://api.github.com/repos/hyperlogue/catchlight")
      .then(response => response.json() as Promise<{ stargazers_count?: number }>)
      .then(({ stargazers_count: count }) => { if (live && count) setStars(count); }, () => {});
    return () => { live = false; };
  }, []);
  return stars;
}

function Command({ label, command }: { label: string; command: string }) {
  const [copied, setCopied] = useState(false);
  const code = useRef<HTMLElement>(null);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), 2000);
    return () => clearTimeout(timer);
  }, [copied]);
  const copy = () => {
    Promise.resolve().then(() => navigator.clipboard.writeText(command)).then(() => setCopied(true), () => {
      // Without clipboard access, select the command for the visitor to copy.
      const selection = getSelection();
      if (!code.current || !selection) return;
      const range = document.createRange();
      range.selectNodeContents(code.current);
      selection.removeAllRanges();
      selection.addRange(range);
    });
  };
  return (
    <div className="home-command">
      <pre><code ref={code}>{command}</code></pre>
      <button type="button" onClick={copy}>
        {copied ? "Copied" : "Copy"}<span className="home-hidden"> the {label} command</span>
      </button>
      <span className="home-hidden" role="status">{copied ? `Copied the ${label} command` : ""}</span>
    </div>
  );
}

function Button({ href, primary, label, kind, hidden }: {
  href: string; primary: boolean; label: string; kind: string; hidden: string;
}) {
  return (
    <a className={`home-button ${primary ? "primary" : "secondary"}`} href={href}>
      <span className="home-hidden">{hidden} </span>{label} <small>{kind}</small>
    </a>
  );
}

function System({ id, name, current, children }: { id: string; name: string; current: boolean; children: ReactNode }) {
  return (
    <article className="home-system" id={id} aria-labelledby={`${id}-title`} data-current={current || undefined}>
      <div className="home-system-name">
        <h3 id={`${id}-title`}>{name}</h3>
        {current && <span className="home-here">This device</span>}
      </div>
      <div className="home-system-body">{children}</div>
    </article>
  );
}

const APPS = [
  {
    name: "Editor", icon: editorIcon, tagline: "Build & rig", status: "available", badge: "Available",
    summary: "Turn a single illustration or layered art into a rigged, animated character.",
    points: ["Auto-rig from a drawing or layered PSD", "Expressions, lip-sync visemes, and controls", "Works alongside AI coding agents"],
  },
  {
    name: "Stage", icon: stageIcon, tagline: "Perform live", status: "beta", badge: "Beta · coming soon",
    summary: "Bring your character to life in real time with face and body tracking.",
    points: ["Real-time face and body tracking", "Direct output to streaming apps", "Works with any Editor model"],
  },
  {
    name: "Studio", icon: studioIcon, tagline: "Render video", status: "planned", badge: "Planned",
    summary: "Render frame-accurate character animations into finished videos.",
    points: ["Render animations as individual shots", "Sequence shots into a finished video", "Works with any Editor model"],
  },
];

const DEMOS = [
  {
    href: "?demo=editor", number: "01 / CREATE", title: "Editor demo", action: "Open the editor",
    text: "Explore Lan’s layers and rig, pose her, and try out animations right in your browser.",
  },
  {
    href: "?demo=face", number: "02 / PERFORM", title: "Face tracking", action: "Try face tracking",
    text: "Turn your head, blink, and speak—Lan mirrors your expressions in real time through your webcam.",
  },
  {
    href: "?demo=lipsync", number: "03 / SPEAK", title: "Lip sync", action: "Try lip sync",
    text: "Play a sample voice in any language, or speak into your microphone, to see Lan’s mouth sync in real time.",
  },
];

export function Home() {
  const platform = usePlatform();
  const { os, arch } = platform;
  const stars = useStars();
  return (
    <div className="home">
      <header className="home-header home-wrap">
        <a className="home-brand" href={import.meta.env.BASE_URL}>
          <img src={logo} alt="" width="36" height="36" />Catchlight
        </a>
        <nav aria-label="Site">
          <ul>
            <li><a href="#apps">Apps</a></li>
            <li><a href="#download">Download</a></li>
            <li><a href="#demos">Demos</a></li>
            <li><a href={DISCUSSIONS}>Community</a></li>
            <li>
              <a className="home-star" href={REPO}>
                <svg viewBox="0 0 16 16" width="20" height="20" aria-hidden="true"><path fill="currentColor" d={GITHUB_MARK} />
                </svg>Star{stars !== undefined && <span>{stars.toLocaleString("en")}</span>}
                <span className="home-hidden"> on GitHub</span>
              </a>
            </li>
          </ul>
        </nav>
      </header>

      <main>
        <section className="home-hero home-wrap" aria-labelledby="home-title">
          <h1 id="home-title">Bring a character to life.</h1>
          <HeroStage />
          <div className="home-hero-body">
            <p className="home-lede">
              Open-source 2.5D character animation. Turn a single illustration into a character that moves, speaks, and looks back at you.
            </p>
            <HeroDownload platform={platform} />
          </div>
        </section>

        <MakingOf />

        <section className="home-section home-wrap" id="apps" aria-labelledby="apps-title">
          <h2 id="apps-title">Apps</h2>
          <p className="home-section-lede">Build your character once, then perform live or render videos.</p>
          <div className="home-apps">
            {APPS.map(app => (
              <article className="home-app" key={app.name} aria-labelledby={`app-${app.name.toLowerCase()}`}>
                <div className="home-app-top">
                  <img src={app.icon} alt="" width="112" height="112" />
                  <span className="home-badge" data-status={app.status}>{app.badge}</span>
                </div>
                <h3 id={`app-${app.name.toLowerCase()}`}>{app.name}</h3>
                <p className="home-tagline">{app.tagline}</p>
                <p className="home-app-summary">{app.summary}</p>
                <ul>{app.points.map(point => <li key={point}>{point}</li>)}</ul>
              </article>
            ))}
          </div>
        </section>

        <section className="home-section home-wrap" id="download" aria-labelledby="download-title">
          <h2 id="download-title">Download Catchlight Editor</h2>
          <p className="home-section-lede">Free and open source for macOS, Windows, and Linux.</p>
          <div className="home-systems">
            <System id="download-macos" name="macOS" current={os === "mac"}>
              <div className="home-buttons">
                <Button href={DOWNLOADS.macArm} primary={os === "mac" && arch !== "x86"}
                  hidden="Download for macOS on" label="Apple silicon" kind=".dmg" />
                <Button href={DOWNLOADS.macIntel} primary={os === "mac" && arch === "x86"}
                  hidden="Download for macOS on" label="Intel" kind=".dmg" />
              </div>
              <p className="home-fine">Signed and notarized. Requires {MACOS}.</p>
            </System>
            <System id="download-windows" name="Windows" current={os === "windows"}>
              <div className="home-buttons">
                <Button href={DOWNLOADS.windows} primary={os === "windows"}
                  hidden="Download for Windows on" label="x64" kind=".zip" />
              </div>
              <p className="home-fine">Or install from PowerShell:</p>
              <Command label="PowerShell" command={INSTALL.windows} />
            </System>
            <System id="download-linux" name="Linux" current={os === "linux"}>
              <div className="home-buttons">
                <Button href={DOWNLOADS.linuxX86} primary={os === "linux" && arch !== "arm"}
                  hidden="Download for Linux on" label="x86_64" kind=".tar.gz" />
                <Button href={DOWNLOADS.linuxArm} primary={os === "linux" && arch === "arm"}
                  hidden="Download for Linux on" label="ARM64" kind=".tar.gz" />
              </div>
              <p className="home-fine">Or install from a terminal:</p>
              <Command label="Linux install" command={INSTALL.linux} />
            </System>
            <System id="download-npm" name="CLI & AI agents" current={false}>
              <p className="home-fine">
                Let AI agents and scripts control the Editor through <code>catchlight-editor-cli</code>. Install both with npm:
              </p>
              <Command label="npm" command={INSTALL.npm} />
            </System>
          </div>
          <p className="home-links">
            <a href={RELEASES}>All releases and release notes</a>
            <a href={`${LATEST}/SHA256SUMS`}>SHA256SUMS</a>
          </p>
        </section>

        <section className="home-section home-wrap" id="demos" aria-labelledby="demos-title">
          <h2 id="demos-title">Demos</h2>
          <p className="home-section-lede">Try Catchlight with Lan, right in your browser.</p>
          <div className="home-demos">
            {DEMOS.map(demo => (
              <a className="home-demo" href={demo.href} key={demo.href}>
                <span className="home-demo-number">{demo.number}</span>
                <h3>{demo.title}</h3>
                <p>{demo.text}</p>
                <strong>{demo.action} <span aria-hidden="true">↗</span></strong>
              </a>
            ))}
          </div>
          <p className="home-fine">Face tracking uses your webcam; lip sync works with your microphone or built-in voice samples. Everything stays in your browser.</p>
        </section>
      </main>

      <footer className="home-footer">
        <div className="home-wrap">
          <a className="home-brand" href={import.meta.env.BASE_URL}>
            <img src={logo} alt="" width="28" height="28" />Catchlight
          </a>
          <p>
            Free and open source under the <a href={`${REPO}/blob/main/LICENSE-MIT`}>MIT</a> or{" "}
            <a href={`${REPO}/blob/main/LICENSE-APACHE`}>Apache 2.0</a> license.
          </p>
          <ul>
            <li><a href={REPO}>GitHub</a></li>
            <li><a href={DISCUSSIONS}>Community</a></li>
            <li><a href={RELEASES}>Releases</a></li>
          </ul>
        </div>
      </footer>
    </div>
  );
}
