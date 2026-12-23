# 4Harness launch film

`4harness-launch-film.mp4` is the finished film (1920x1080, 60 fps, 101 s). `audio/` holds the final mix plus separate voice and music-and-effects tracks for re-editing.

## Changing it

Every frame is drawn by code in `source/src` (three.js) and rendered to video by a headless browser.

- Words and timing: `source/cues.json` (sections, in beats at 90 BPM) and `source/vo.json` (narration, in seconds)
- Scenes: `source/src/acts/one.js`, `two.js`, `three.js`
- App screenshots: `source/ui/capture.mjs` photographs the real GUI. Set `UI_DIR` to `crates/harness-server/ui`

```sh
npm install --prefix tools ffmpeg-static playwright-core   # run in launch-video/
cd source && npm install
node tools/render.mjs sheet still.png --t 58.6 --scale 1 --n 8
node tools/render.mjs video part.mp4 --range 54,62         # add --scale 2 for 4K
```

`tools/render.mjs` expects Playwright's Chromium headless shell on macOS; update the path at the top of the file if your version differs.

## Credits

Horse: Eadweard Muybridge, *The Horse in Motion*, 1878 (public domain). Instrument samples: VSCO 2 CE and VCSL (CC0). Type: Geist (OFL). Narration is synthetic (Qwen TTS, Apache-2.0).
