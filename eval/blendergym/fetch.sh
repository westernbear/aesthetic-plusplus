#!/bin/sh
# BlenderGym's placement and lighting tasks 1-10 (its own "subset") as a task file for `aes eval`:
#   eval/blendergym/fetch.sh && aes eval eval/blendergym/data/tasks.json
# BlenderGym states no license, so none of its data is in this repository: this downloads it
# (2 GB) into eval/blendergym/data/, which git ignores.
set -eu
cd "$(dirname "$0")"
mkdir -p data
zip=data/bench_data.zip
[ -f $zip ] || curl -fL -o $zip https://huggingface.co/datasets/richard-guyunqi/BG_bench_data/resolve/main/bench_data.zip
data=$(cd data && pwd)
sep=""
echo "[" > data/tasks.json
for task in placement lighting; do
  case $task in
    placement) text="Move the objects so the camera view matches the reference image. Change nothing else." ;;
    lighting) text="Change the lights so the camera view matches the reference image. Change nothing else." ;;
  esac
  unzip -qo $zip "bench_data/blender_files/${task}_*" -d data
  for i in 1 2 3 4 5 6 7 8 9 10; do
    id=$task$i
    unzip -qo $zip "bench_data/$id/*" -d data
    dir=data/bench_data/$id
    # blender_files/<task>_<a>_<b>.blend is the scene of instances a to b.
    for f in data/bench_data/blender_files/${task}_*.blend; do
      range=$(basename $f .blend | cut -d_ -f2-)
      [ $i -ge ${range%_*} ] && [ $i -le ${range#*_} ] && blend=$data/bench_data/blender_files/$(basename $f)
    done
    # BlenderGym runs start.py and goal.py with that file open; the server starts every
    # program from an empty scene, so each opens the file first.
    for s in start goal; do
      { echo "import bpy"
        echo "bpy.ops.wm.open_mainfile(filepath=\"$blend\")"
        cat $dir/$s.py; } > $dir/aes_$s.py
    done
    reference=$(cd data && ls bench_data/$id/renders/goal/*.png | head -1)
    printf '%s  {"id": "%s", "text": "%s", "reference": "%s", "start": "bench_data/%s/aes_start.py", "goal": "bench_data/%s/aes_goal.py"}\n' \
      "$sep" "$id" "$text" "$reference" "$id" "$id" >> data/tasks.json
    sep=","
  done
done
echo "]" >> data/tasks.json
