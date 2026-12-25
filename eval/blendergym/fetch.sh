#!/bin/sh
# BlenderGym's tasks as a task file for `aes eval`:
#   eval/blendergym/fetch.sh && aes eval eval/blendergym/data/tasks.json
# All five categories, or the ones named: `fetch.sh placement lighting`. BlenderGym calls
# instances 1-10 of each its subset: `aes eval --only` takes some of the tasks.
# BlenderGym states no license, so none of its data is in this repository: this downloads it
# (2 GB, 5 GB unpacked) into eval/blendergym/data/, which git ignores.
set -eu
cd "$(dirname "$0")"
mkdir -p data
zip=data/bench_data.zip
# Pinned to one dataset commit and its zip's SHA-256: the zip's programs run in Blender.
rev=e519b50a5e87901f43b5a894a56e820bdc3a68a9
sum=119e94735c7b9f68aa75e4870d18581f3fe3a736fbb8b0d07589e972230e2bf2
[ -f $zip ] || curl -fL -o $zip https://huggingface.co/datasets/richard-guyunqi/BG_bench_data/resolve/$rev/bench_data.zip
echo "$sum  $zip" | sha256sum -c --quiet - || { echo "$zip is not the pinned BlenderGym data; delete it and run again" >&2; exit 1; }
[ $# -gt 0 ] || set -- placement lighting blendshape material geometry

# Material and geometry programs build their nodes with infinigen's helpers (BSD-3-Clause),
# from the fork BlenderGym installs. The rest of infinigen and what it needs are not used: the
# stubs only let the helpers import.
infinigen=5d998a433f327cb27656bcf19ba557d614fe5f9b
if [ ! -f data/infinigen/infinigen/core/surface.py ]; then
  git clone -q --filter=blob:none --no-checkout https://github.com/richard-guyunqi/infinigen.git data/infinigen
  git -C data/infinigen sparse-checkout set infinigen/core/nodes infinigen/core/util
  git -C data/infinigen checkout -q $infinigen
fi
stubs=data/stubs
mkdir -p $stubs/matplotlib
: > $stubs/cv2.py
: > $stubs/trimesh.py
: > $stubs/matplotlib/__init__.py
: > $stubs/matplotlib/colors.py
printf 'def tqdm(items, **_):\n    return items\n\n\ntrange = range\n' > $stubs/tqdm.py
printf 'def configurable(f=None, **_):\n    return f if callable(f) else lambda g: g\n' > $stubs/gin.py

# Blender on Windows reads no /c/... paths.
data=$(cd data && { pwd -W 2>/dev/null || pwd; })
unzip -qn $zip -d data
sep=""
echo "[" > data/tasks.json
for task in "$@"; do
  case $task in
    placement) text="Move the objects so the camera view matches the reference image. Change nothing else." ;;
    lighting) text="Change the lights so the camera view matches the reference image. Change nothing else." ;;
    blendshape) text="Change the weights of the shapes' morphs so the camera view matches the reference image. Change nothing else." ;;
    material) text="Change the material so the camera view matches the reference image. Change nothing else." ;;
    geometry) text="Change the shape so the camera view matches the reference image. Leave the camera and the lights as they are." ;;
    *) echo "no BlenderGym category is called $task" >&2; exit 1 ;;
  esac
  for f in $(ls data/bench_data/blender_files/${task}_*.blend | sort -t_ -k4 -n); do
    # blender_files/<task>_<a>_<b>.blend is the scene of instances a to b.
    range=$(basename "$f" .blend | cut -d_ -f2-)
    for i in $(seq "${range%_*}" "${range#*_}"); do
      id=$task$i
      dir=data/bench_data/$id
      [ -f $dir/goal.py ] || continue
      # BlenderGym runs start.py and goal.py with that file open and shows Camera1's picture;
      # the server starts every program from an empty scene.
      for s in start goal; do
        { echo "import bpy, sys"
          echo "sys.path += [p for p in (\"$data/infinigen\", \"$data/stubs\") if p not in sys.path]"
          echo "bpy.ops.wm.open_mainfile(filepath=\"$data/bench_data/blender_files/$(basename "$f")\")"
          echo "bpy.context.scene.camera = bpy.data.objects.get(\"Camera1\", bpy.context.scene.camera)"
          echo "bpy.context.scene.render.resolution_x = bpy.context.scene.render.resolution_y = 512"
          cat $dir/$s.py; } > $dir/aes_$s.py
      done
      # It scores the picture of every camera it rendered: CameraN's is renderN.png.
      cameras=$(ls $dir/renders/goal | sed -n 's/^render\([0-9]*\)\.png$/"Camera\1"/p' | paste -sd, -)
      printf '%s  {"id": "%s", "text": "%s", "reference": "bench_data/%s/renders/goal/render1.png", "start": "bench_data/%s/aes_start.py", "goal": "bench_data/%s/aes_goal.py", "cameras": [%s]}\n' \
        "$sep" "$id" "$text" "$id" "$id" "$id" "$cameras" >> data/tasks.json
      sep=","
    done
  done
done
echo "]" >> data/tasks.json
