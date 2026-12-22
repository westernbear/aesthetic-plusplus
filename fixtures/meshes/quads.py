"""Two unit quads side by side facing +Z, each with a four-color image: the left one a PNG in
the binary chunk, the right one a JPEG in a data URI."""
import base64, json, struct, subprocess, sys
def image(codec, colors):
    raw = bytes(c for y in range(32) for x in range(32) for c in colors[(y >= 16) * 2 + (x >= 16)])
    enc = {"png": ["-c:v", "png"], "jpeg": ["-c:v", "mjpeg", "-pix_fmt", "yuvj444p", "-q:v", "1"]}[codec]
    cmd = ["ffmpeg", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "32x32", "-i", "-", *enc,
           "-frames:v", "1", "-f", "image2pipe", "-"]
    return subprocess.run(cmd, input=raw, stdout=subprocess.PIPE, check=True).stdout

R, G, B, Y = (255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0)
png, jpg = image("png", [R, G, B, Y]), image("jpeg", [Y, B, G, R])
# glTF puts UV (0, 0) at the image's top left.
corners = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)]
pos = lambda dx: b"".join(struct.pack("<3f", x + dx, y, 0) for x, y in corners)
uv = b"".join(struct.pack("<2f", x + 0.5, 0.5 - y) for x, y in corners)
idx = struct.pack("<6I", 0, 1, 2, 0, 2, 3)
chunks, views = b"", []
for data in (pos(-0.55), pos(0.55), uv, idx, png):
    views.append({"buffer": 0, "byteOffset": len(chunks), "byteLength": len(data)})
    chunks += data + b"\0" * (-len(data) % 4)
uri = lambda mime, b: f"data:{mime};base64," + base64.b64encode(b).decode()
acc = lambda view, ct, n, ty, **k: {"bufferView": view, "componentType": ct, "count": n, "type": ty, **k}
prim = lambda p, m: {"attributes": {"POSITION": p, "TEXCOORD_0": 2}, "indices": 3, "material": m}
g = {
    "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
    "meshes": [{"primitives": [prim(0, 0), prim(1, 1)]}],
    "accessors": [acc(0, 5126, 4, "VEC3", min=[-1.05, -0.5, 0], max=[-0.05, 0.5, 0]),
                  acc(1, 5126, 4, "VEC3", min=[0.05, -0.5, 0], max=[1.05, 0.5, 0]),
                  acc(2, 5126, 4, "VEC2"), acc(3, 5125, 6, "SCALAR")],
    "bufferViews": views, "buffers": [{"byteLength": len(chunks)}],
    "images": [{"bufferView": 4, "mimeType": "image/png"}, {"uri": uri("image/jpeg", jpg)}],
    "textures": [{"source": 0}, {"source": 1}],
    "materials": [
        {"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0, "roughnessFactor": 1}},
        {"pbrMetallicRoughness": {"baseColorTexture": {"index": 1}, "baseColorFactor": [0.5, 0.5, 0.5, 1],
                                  "metallicRoughnessTexture": {"index": 0}, "roughnessFactor": 0.5},
         "emissiveTexture": {"index": 1}, "emissiveFactor": [1, 1, 1], "normalTexture": {"index": 0},
         "alphaMode": "BLEND"}],
}
text = json.dumps(g).encode()
text += b" " * (-len(text) % 4)
out = b"glTF" + struct.pack("<II", 2, 12 + 8 + len(text) + 8 + len(chunks))
out += struct.pack("<I", len(text)) + b"JSON" + text + struct.pack("<I", len(chunks)) + b"BIN\0" + chunks
open(sys.argv[1], "wb").write(out)
print(len(out))
