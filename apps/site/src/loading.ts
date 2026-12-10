export function showLoading(label: string, detail: string, fraction?: number): void {
  const title = document.getElementById("loading-label");
  const description = document.getElementById("loading-detail");
  const bar = document.getElementById("loading-progress") as HTMLProgressElement | null;
  if (title) title.textContent = label;
  if (description) description.textContent = detail;
  if (bar) {
    bar.setAttribute("aria-label", label);
    if (fraction === undefined) bar.removeAttribute("value");
    else bar.value = fraction;
  }
}

export async function downloadModel(
  url: string, name: string, modelSize?: number, show: typeof showLoading = showLoading,
): Promise<Uint8Array> {
  let total = modelSize !== undefined && Number.isFinite(modelSize) && modelSize > 0 ? modelSize : undefined;
  const describe = (received: number) => {
    const size = `${(received / 1048576).toFixed(1)} MB`;
    show("Downloading model…", total !== undefined && received <= total
      ? `${name} · ${size} / ${(total / 1048576).toFixed(1)} MB · ${Math.floor(received / total * 100)}%`
      : `${name} · ${size} received`, total !== undefined && received <= total ? received / total : undefined);
  };
  describe(0);
  const response = await fetch(url);
  if (!response.ok) {
    throw new Error(`fetching ${url} failed: ${response.status} ${response.statusText}`);
  }
  // A development override may only have a size in its response headers.
  const length = Number(response.headers.get("content-length"));
  const encoding = response.headers.get("content-encoding");
  if (total === undefined && (!encoding || encoding === "identity") && Number.isFinite(length) && length > 0) total = length;
  describe(0);
  if (!response.body) {
    const bytes = new Uint8Array(await response.arrayBuffer());
    describe(bytes.length);
    return bytes;
  }
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let received = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      chunks.push(value);
      received += value.length;
      describe(received);
    }
  } finally {
    reader.releaseLock();
  }
  const bytes = new Uint8Array(received);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.length;
  }
  return bytes;
}

/** Let the browser paint the processing state before synchronous wasm work. */
export async function showProcessing(name: string): Promise<void> {
  showLoading("Processing model…", `${name} · Preparing the model and textures`);
  await new Promise<void>(resolve => requestAnimationFrame(() => setTimeout(resolve, 0)));
}

export function report(cause: unknown): void {
  const pre = document.getElementById("failure");
  console.error(cause);
  if (!pre) return;
  pre.hidden = false;
  pre.textContent = `${pre.textContent ?? ""}${describe(cause)}\n`;
}

function describe(cause: unknown): string {
  if (cause instanceof Error) {
    return cause.cause === undefined ? cause.message : `${cause.message}: ${describe(cause.cause)}`;
  }
  return String(cause);
}
