import { useEffect, useRef, useState, type ReactNode } from "react";
import stageIcon from "../../../assets/app-icons/stage.svg";
import studioIcon from "../../../assets/app-icons/studio.svg";
import logo from "../../../assets/logo-transparent.svg";
import editorIcon from "../../../crates/catchlight-editor/macos/AppIcon.svg";

const REPO = "https://github.com/hyperlogue/catchlight";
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

function heroDownload({ os, arch }: Platform): { href: string; note: ReactNode } {
  const all = <a href="#download">All downloads</a>;
  switch (os) {
    case "mac":
      if (arch === "x86") return { href: DOWNLOADS.macIntel, note: <>For Intel Macs, {MACOS} · {all}</> };
      if (arch === "arm") return { href: DOWNLOADS.macArm, note: <>For Apple silicon Macs, {MACOS} · {all}</> };
      return {
        href: DOWNLOADS.macArm,
        note: <>For Apple silicon Macs, {MACOS} · <a href={DOWNLOADS.macIntel}>Download for Intel Macs</a></>,
      };
    case "windows":
      return { href: DOWNLOADS.windows, note: <>For Windows on x64 · {all}</> };
    case "linux":
      return arch === "arm"
        ? { href: DOWNLOADS.linuxArm, note: <>For Linux on ARM64 · {all}</> }
        : { href: DOWNLOADS.linuxX86, note: <>For Linux on x86_64 · {all}</> };
    default:
      return { href: "#download", note: "For macOS, Windows and Linux." };
  }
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
    name: "Editor", icon: editorIcon, tagline: "Author a model", status: "available", badge: "Available",
    summary: "Turn layered art into a rigged, animated character.",
    points: ["Auto-rig from layered art", "Expressions, visemes, controls", "Agents edit alongside you"],
  },
  {
    name: "Stage", icon: stageIcon, tagline: "Perform live", status: "beta", badge: "Beta · coming soon",
    summary: "Perform your character live from face and body tracking.",
    points: ["Real-time tracking", "Frames out to streaming apps", "Loads any Editor model"],
  },
  {
    name: "Studio", icon: studioIcon, tagline: "Film offline", status: "planned", badge: "Planned",
    summary: "Film your character offline, exact frame by frame.",
    points: ["Render animations as shots", "Compose shots into a video", "Loads any Editor model"],
  },
];

const DEMOS = [
  {
    href: "?demo=editor", number: "01 / CREATE", title: "Editor demo", action: "Open the editor",
    text: "Explore Lan’s rig, pose the character, and shape your own animation in the editor.",
  },
  {
    href: "?demo=face", number: "02 / PERFORM", title: "Face tracking", action: "Try face tracking",
    text: "Turn your head, blink, and speak. Watch Lan follow your expressions through your camera.",
  },
  {
    href: "?demo=lipsync", number: "03 / SPEAK", title: "Lip sync", action: "Try lip sync",
    text: "Play a voice in any language, or speak into your microphone, and watch Lan’s mouth follow.",
  },
];

export function Home() {
  const platform = usePlatform();
  const hero = heroDownload(platform);
  const { os, arch } = platform;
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
            <li><a href={REPO}>GitHub</a></li>
          </ul>
        </nav>
      </header>

      <main>
        <section className="home-hero home-wrap" aria-labelledby="home-title">
          <div>
            <h1 id="home-title">Bring a character to life.</h1>
            <p className="home-lede">Catchlight is open-source 2.5D character animation by mesh deformation.</p>
            <div className="home-actions">
              <a className="home-button primary large" href={hero.href}>Download Catchlight Editor</a>
              <a className="home-button secondary large" href="?demo=editor">Try it in your browser</a>
            </div>
            <p className="home-note">{hero.note}</p>
          </div>
          <img className="home-hero-art" src={editorIcon} alt="" width="320" height="320" />
        </section>

        <section className="home-section home-wrap" id="apps" aria-labelledby="apps-title">
          <h2 id="apps-title">Apps</h2>
          <p className="home-section-lede">Author a character once, then perform it live or film it.</p>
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
          <p className="home-section-lede">Free and open source, for macOS, Windows and Linux.</p>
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
            <System id="download-npm" name="For agents" current={false}>
              <p className="home-fine">
                Agents drive the Editor through <code>catchlight-editor-cli</code>. Install both from npm:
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
          <p className="home-fine">Face tracking needs a camera; lip sync can use a microphone or a sample voice.</p>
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
            <li><a href={RELEASES}>Releases</a></li>
          </ul>
        </div>
      </footer>
    </div>
  );
}
