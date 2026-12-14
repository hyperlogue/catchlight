import type { MeshPlayer } from "@catchlight/wasm/mesh.js";
import { fitCamera, worldAt, type Bounds } from "@catchlight/player";

interface Part {
  texture: number;
  first: number;
  count: number;
  threshold: number;
}

type Mesh = (Part | { mask_parts: number[] }) & {
  blend: string;
  masks: [number, "mask" | "dodge"][];
};

interface Layout {
  version: number;
  bounds: [number, number, number, number];
  textures: [number, number][];
  meshes: (Mesh | null)[];
}

type GL = WebGL2RenderingContext;

function program(gl: GL, vertex: string, fragment: string) {
  const result = gl.createProgram()!;
  for (const [type, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]] as const) {
    const shader = gl.createShader(type)!;
    gl.shaderSource(shader, "#version 300 es\nprecision highp float;\n" + source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(shader)!);
    gl.attachShader(result, shader);
    gl.deleteShader(shader);
  }
  gl.linkProgram(result);
  if (!gl.getProgramParameter(result, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(result)!);
  return result;
}

const vertex = `
layout(location=0) in vec2 position;
layout(location=1) in vec2 uv;
uniform vec4 camera;
uniform bool blit;
out vec2 tex;
void main() {
  if (blit) {
    tex = vec2(gl_VertexID == 1 ? 2. : 0., gl_VertexID == 2 ? 2. : 0.);
    gl_Position = vec4(tex * 2. - 1., 0., 1.);
    return;
  }
  gl_Position = vec4((position - camera.xy) * camera.zw, 0., 1.);
  tex = uv;
}`;

const fragment = `
in vec2 tex;
uniform sampler2D image, backdrop;
uniform float threshold, opacity;
uniform vec3 tint, screen;
uniform int mode;
out vec4 color;
void main() {
  vec4 c = texture(image, tex);
  if (any(lessThan(tex, vec2(0.))) || any(greaterThan(tex, vec2(1.)))) discard;
  if (mode == -1) {
    if (c.a <= threshold) discard;
    color = vec4(1.);
    return;
  }
  c.rgb = (1. - (1. - c.rgb) * (1. - screen * c.a)) * tint;
  color = c * opacity;
  if (mode > 0) {
    if (color.a < .001) discard;
    vec4 dst = texelFetch(backdrop, ivec2(gl_FragCoord.xy), 0);
    vec3 s = color.rgb / color.a;
    vec3 d = dst.rgb / max(dst.a, .0001);
    vec3 blend = mode == 1 ? 1. - (1. - d) / max(s, .0001)
      : mode == 2 ? s + d - 1.
      : mix(2. * s * d, 1. - 2. * (1. - s) * (1. - d), step(.5, d));
    color.rgb = mix(color.rgb, clamp(blend, 0., 1.) * color.a, dst.a);
  }
}`;

// The intermediate target blends in linear light. A transparent browser canvas
// expects premultiplied sRGB, including at the edges of partially opaque parts.
const present = `
uniform sampler2D frame;
out vec4 color;
void main() {
  vec4 c = texelFetch(frame, ivec2(gl_FragCoord.xy), 0);
  vec3 v = clamp(c.rgb / max(c.a, .0001), 0., 1.);
  vec3 srgb = mix(12.92 * v, 1.055 * pow(v, vec3(1./2.4)) - .055, step(.0031308, v));
  color = vec4(srgb * c.a, c.a);
}`;

function blendMode(gl: GL, mode: string) {
  gl.blendEquation(gl.FUNC_ADD);
  switch (mode) {
    case "Multiply": gl.blendFunc(gl.DST_COLOR, gl.ONE_MINUS_SRC_ALPHA); break;
    case "ClipToLower": gl.blendFunc(gl.DST_ALPHA, gl.ONE_MINUS_SRC_ALPHA); break;
    case "SliceFromLower": gl.blendFunc(gl.ZERO, gl.ONE_MINUS_SRC_ALPHA); break;
    case "Inverse": gl.blendFunc(gl.ONE_MINUS_DST_COLOR, gl.ONE_MINUS_SRC_ALPHA); break;
    case "ColorDodge": gl.blendFunc(gl.DST_COLOR, gl.ONE); break;
    case "LinearDodge":
    case "Screen": gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_COLOR); break;
    case "Subtract": gl.blendEquation(gl.FUNC_REVERSE_SUBTRACT); gl.blendFunc(gl.ONE, gl.ONE); break;
    case "Add": gl.blendFunc(gl.ONE, gl.ONE); break;
    case "Darken": gl.blendEquation(gl.MIN); break;
    case "Lighten": gl.blendEquation(gl.MAX); break;
    default: gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
  }
}

export function renderer(gl: GL, player: MeshPlayer, memory: WebAssembly.Memory, zone?: string, resources = player) {
  const { version, bounds, textures, meshes }: Layout = JSON.parse(resources.layout());
  if (version !== 2) throw Error("Incompatible Catchlight mesh format");
  const width = gl.drawingBufferWidth;
  const height = gl.drawingBufferHeight;
  const drawProgram = program(gl, vertex, fragment);
  const finish = program(gl, `
    void main() {
      gl_Position = vec4(gl_VertexID == 1 ? 3. : -1., gl_VertexID == 2 ? 3. : -1., 0., 1.);
    }`, present);
  gl.useProgram(drawProgram);
  const uniform = (name: string) => gl.getUniformLocation(drawProgram, name);
  const opacity = uniform("opacity"), tint = uniform("tint"), screen = uniform("screen");
  const blit = uniform("blit"), mode = uniform("mode"), threshold = uniform("threshold");
  gl.uniform1i(uniform("backdrop"), 1);
  const area = zone ? player.zone_bounds(zone) : bounds;
  if (!area) throw Error("Unknown camera zone: " + zone);
  const camera = fitCamera(Array.from(area) as Bounds, { width, height }, zone ? 0.32 : 0.03)!;
  const scale = 2 * height / camera.height;
  gl.uniform4f(uniform("camera"), ...camera.center, scale / width, scale / height);

  const uv = resources.take_uvs();
  gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, resources.take_indices(), gl.STATIC_DRAW);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, uv, gl.STATIC_DRAW);
  gl.vertexAttribPointer(1, 2, gl.FLOAT, false, 0, 0);
  gl.enableVertexAttribArray(1);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, uv.byteLength, gl.DYNAMIC_DRAW);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  gl.enableVertexAttribArray(0);

  // A pinched lip corner can compress many texels along just one axis.
  // Isotropic mip filtering smears the outline into a vertical streak.
  const anisotropy = gl.getExtension("EXT_texture_filter_anisotropic");
  const samples = anisotropy ? Math.min(8, gl.getParameter(anisotropy.MAX_TEXTURE_MAX_ANISOTROPY_EXT)) : 1;
  function texture(w: number, h: number, pixels: Uint8Array | null) {
    const image = gl.createTexture()!;
    gl.bindTexture(gl.TEXTURE_2D, image);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, pixels ? gl.LINEAR_MIPMAP_LINEAR : gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.SRGB8_ALPHA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
    if (pixels) {
      if (anisotropy) gl.texParameterf(gl.TEXTURE_2D, anisotropy.TEXTURE_MAX_ANISOTROPY_EXT, samples);
      gl.generateMipmap(gl.TEXTURE_2D);
    }
    return image;
  }
  const images = textures.map(([w, h], i) => {
    const offset = resources.texture(i);
    return texture(w, h, new Uint8Array(memory.buffer, offset, w * h * 4));
  });
  resources.release_textures();
  // A group's children finish before masking the parent, so all nesting
  // levels can share the stencil and one color target per depth suffices.
  const stencil = gl.createRenderbuffer();
  gl.bindRenderbuffer(gl.RENDERBUFFER, stencil);
  gl.renderbufferStorage(gl.RENDERBUFFER, gl.STENCIL_INDEX8, width, height);
  function layer() {
    const image = texture(width, height, null);
    const buffer = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, buffer);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, image, 0);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.STENCIL_ATTACHMENT, gl.RENDERBUFFER, stencil);
    if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) {
      throw Error("Cannot allocate character framebuffer");
    }
    return { image, buffer };
  }
  const layers = [layer()];
  gl.activeTexture(gl.TEXTURE1);
  texture(width, height, null);
  gl.activeTexture(gl.TEXTURE0);

  function paint(mesh: Part) {
    gl.uniform1i(blit, 0);
    gl.bindTexture(gl.TEXTURE_2D, images[mesh.texture]!);
    gl.drawElements(gl.TRIANGLES, mesh.count, gl.UNSIGNED_INT, mesh.first * 4);
  }

  function silhouette(part: Part) {
    gl.uniform1f(threshold, part.threshold);
    paint(part);
  }

  function mask(mesh: Mesh) {
    if (!mesh.masks.length) {
      gl.disable(gl.STENCIL_TEST);
      return;
    }
    gl.enable(gl.STENCIL_TEST);
    gl.clearStencil(mesh.masks.some(([, kind]) => kind === "mask") ? 0 : 1);
    gl.clear(gl.STENCIL_BUFFER_BIT);
    gl.stencilOp(gl.KEEP, gl.KEEP, gl.REPLACE);
    gl.colorMask(false, false, false, false);
    gl.uniform1i(mode, -1);
    for (const [slot, kind] of mesh.masks) {
      const source = meshes[slot]!;
      gl.stencilFunc(gl.ALWAYS, kind === "mask" ? 1 : 0, 255);
      if ("mask_parts" in source) {
        if (player.composite_mask_visible(slot)) {
          for (const child of source.mask_parts) silhouette(meshes[child] as Part);
        }
      } else silhouette(source);
    }
    gl.colorMask(true, true, true, true);
    gl.stencilOp(gl.KEEP, gl.KEEP, gl.KEEP);
    gl.stencilFunc(gl.EQUAL, 1, 255);
  }

  function upload(count: number) {
    const xy = new Float32Array(memory.buffer, player.positions(), uv.length);
    const packets = new Float32Array(memory.buffer, player.draws(), count * 9);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, xy);
    return packets;
  }

  const first = new Int32Array(meshes.length + 1);
  function scope(packets: Float32Array, parent: number, depth: number) {
    const target = layers[depth] ??= layer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, target.buffer);
    gl.clear(gl.COLOR_BUFFER_BIT);
    for (let i = first[parent + 1]!; i >= 0 && i < packets.length && packets[i + 8] === parent; i += 9) {
      const slot = packets[i]!;
      const mesh = meshes[slot]!;
      if ("mask_parts" in mesh) {
        if (first[slot + 1] === -1) continue;
        scope(packets, slot, depth + 1);
        gl.bindFramebuffer(gl.FRAMEBUFFER, target.buffer);
      }
      mask(mesh);
      const blend = mesh.blend;
      const effect = blend === "ColorBurn" ? 1 : blend === "LinearBurn" ? 2 : blend === "Overlay" ? 3 : 0;
      if (effect) {
        gl.activeTexture(gl.TEXTURE1);
        gl.copyTexSubImage2D(gl.TEXTURE_2D, 0, 0, 0, 0, 0, width, height);
        gl.activeTexture(gl.TEXTURE0);
      }
      gl.uniform1i(mode, effect);
      gl.uniform1f(opacity, packets[i + 1]!);
      gl.uniform3fv(tint, packets, i + 2, 3);
      gl.uniform3fv(screen, packets, i + 5, 3);
      blendMode(gl, blend);
      if ("mask_parts" in mesh) {
        gl.uniform1i(blit, 1);
        gl.bindTexture(gl.TEXTURE_2D, layers[depth + 1]!.image);
        gl.drawArrays(gl.TRIANGLES, 0, 3);
      } else paint(mesh);
    }
  }

  function draw(packets: Float32Array) {
    // DrawOrder puts each scope into a contiguous, back-to-front run.
    first.fill(-1);
    for (let i = packets.length - 9; i >= 0; i -= 9) first[packets[i + 8]! + 1] = i;
    gl.useProgram(drawProgram);
    gl.enable(gl.BLEND);
    scope(packets, -1, 0);
    gl.disable(gl.STENCIL_TEST);
    gl.disable(gl.BLEND);
    gl.useProgram(finish);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.bindTexture(gl.TEXTURE_2D, layers[0]!.image);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
  return {
    upload, draw,
    world(x: number, y: number) { return worldAt(camera, { width, height }, [x, y]); },
  };
}
