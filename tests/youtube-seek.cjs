// Live regression: exercise a real player outside its buffer without altering the Mac's network.
const { createConnection } = require("node:net");
const { once } = require("node:events");
const { setTimeout: delay } = require("node:timers/promises");

async function requireCudy() {
  const sock = createConnection("/var/run/com.jellybebra.zapret-cudy.sock");
  sock.setTimeout(3000, () => sock.destroy(new Error("Cudy status timed out")));
  try {
    await once(sock, "connect");
    sock.write('{"command":"status"}\n');
    let line = "";
    for await (const chunk of sock) {
      line += chunk;
      if (line.includes("\n")) {
        if (!JSON.parse(line.split("\n")[0]).running) throw new Error("Enable Cudy before testing");
        return;
      }
    }
    throw new Error("No Cudy status");
  } finally { sock.destroy(); }
}

// The 2160p menu item can produce 3840x1920 for a 2:1 film. Require the
// matching decoded width and quality level before accepting a shorter frame.
function matchesQuality(state, height) {
  return !height || state.height === height ||
    (state.height > 0 && state.height < height && state.width === Math.round(height * 16 / 9) &&
      state.quality === "hd" + height);
}

// A timestamp in a watch URL or a seek can advance currentTime without
// playing a single frame. Count only the interval at the requested quality.
function playbackWindow(height) {
  let first, previous, advancing;
  return (state, now) => {
    if (!state.frames || state.seeking || !matchesQuality(state, height)) {
      first = previous = advancing = undefined;
      return 0;
    }
    // A resumed stream may advance again before the 18 s deadlock timeout.
    // Exclude the interrupted interval even if the decoder kept its counters.
    const sample = {time: state.time, frames: state.frames, at: now};
    if (!first || state.frames < previous.frames || state.time < previous.time ||
        state.time - previous.time > (now - previous.at) / 1000 + 1 ||
        now - advancing.at - (state.time - advancing.time) * 1000 >= 3000 ||
        (state.frames === advancing.frames && now - advancing.at >= 3000)) {
      first = advancing = sample;
    } else if (state.frames > advancing.frames && state.time > advancing.time) {
      advancing = sample;
    }
    previous = sample;
    return Math.min(advancing.time - first.time, (advancing.at - first.at) / 1000);
  };
}

function observeMedia(session) {
  const inflight = new Map(), hosts = new Set(), protocols = new Set();
  const attempted = new Set();
  let bytes = 0, smallReplies = 0, rejected = false, longestGap;
  // Use CDP's monotonic clock. Ignore normal gaps between separate requests.
  function recordGap(item, timestamp) {
    const ms = Math.round((timestamp - item.last) * 1000);
    if (ms >= 2000 && (!longestGap || ms > longestGap.ms)) {
      longestGap = {host: item.host, ms, afterBytes: item.received};
    }
    item.last = timestamp;
  }
  session.on("Network.requestWillBeSent", ({requestId, request, timestamp}) => {
    inflight.delete(requestId);
    if (!request.url.startsWith("https://")) return;
    const peer = new URL(request.url);
    if (peer.hostname.endsWith(".googlevideo.com") && peer.pathname === "/videoplayback") {
      attempted.add(peer.hostname);
      inflight.set(requestId, {host: peer.hostname, received: 0, last: timestamp});
    } else if (peer.hostname === "www.youtube.com" && peer.pathname === "/api/stats/qoe") {
      // Some clients use a POST. Retain just the reported error flag.
      rejected ||= peer.search.includes("ump.spsrejectfailure") ||
        (request.postData ?? "").includes("ump.spsrejectfailure");
    }
  });
  session.on("Network.responseReceived", ({requestId, response}) => {
    const item = inflight.get(requestId);
    if (item && [200, 206].includes(response.status) && !response.fromDiskCache) {
      hosts.add(item.host);
      item.protocol = response.protocol;
    }
  });
  session.on("Network.dataReceived", ({requestId, dataLength, timestamp}) => {
    const item = inflight.get(requestId);
    if (!item?.protocol || !dataLength) return;
    recordGap(item, timestamp);
    const before = item.received;
    item.received += dataLength;
    if (item.received > 16384) {
      bytes += before > 16384 ? dataLength : item.received;
      protocols.add(item.protocol);
    }
  });
  session.on("Network.loadingFailed", ({requestId, timestamp}) => {
    const item = inflight.get(requestId);
    if (item) recordGap(item, timestamp);
    inflight.delete(requestId);
  });
  session.on("Network.loadingFinished", ({requestId}) => {
    const item = inflight.get(requestId);
    if (item?.protocol && item.received <= 16384) smallReplies++;
    inflight.delete(requestId);
  });
  return {
    reset() {
      // No response from an earlier request can count after a seek.
      inflight.clear(); hosts.clear(); protocols.clear(); attempted.clear();
      bytes = smallReplies = 0;
      rejected = false;
      longestGap = undefined;
    },
    snapshot: () => ({bytes, protocols: [...protocols], hosts: [...hosts], smallReplies,
      ...(attempted.size > hosts.size ? {withoutSuccess: [...attempted].filter(h => !hosts.has(h))} : {}),
      ...(longestGap ? {longestGap} : {}),
      ...(rejected ? {playerError: "ump.spsrejectfailure"} : {})})
  };
}

async function waitForFirstFrame(page, videoId, media) {
  try {
    await page.waitForFunction(id => {
      const player = document.querySelector("#movie_player");
      const v = player?.querySelector("video");
      if (!v || player.getVideoData?.()?.video_id !== id || player.classList.contains("ad-showing"))
        return false;
      const q = v.getVideoPlaybackQuality();
      return v.readyState >= 2 && q.totalVideoFrames > q.droppedVideoFrames;
    }, videoId, {timeout:25000});
  } catch (error) {
    if (error.name !== "TimeoutError") throw error;
    throw new Error("No first frame after 25 seconds: " + JSON.stringify(media.snapshot()), {cause: error});
  }
}

function readPlayer(v) {
  const q = v.getVideoPlaybackQuality();
  return {time: v.currentTime, frames: q.totalVideoFrames - q.droppedVideoFrames,
    ready: v.readyState, width: v.videoWidth, height: v.videoHeight,
    quality: v.closest("#movie_player")?.getPlaybackQuality?.(),
    duration: v.duration, seeking: v.seeking,
    buffered: Array.from({length: v.buffered.length}, (_, i) => [v.buffered.start(i), v.buffered.end(i)])};
}

async function watchContinuously(page, media, height, seconds) {
  const elapsed = playbackWindow(height);
  let previous, lastPlaying, lastProgress = Date.now();
  const started = Date.now();
  while (Date.now() - started < (seconds + 60) * 1000) {
    const state = await page.locator("video").first().evaluate(readPlayer);
    const now = Date.now();
    const played = elapsed(state, now);
    if (state.duration > 0 && state.duration - state.time + played < seconds - 0.1)
      throw Error(`Less than ${seconds}s of video available from the starting position`);
    if (previous && state.time > previous.time && state.frames > previous.frames) {
      lastProgress = now;
      lastPlaying = {time: state.time, width: state.width, height: state.height, frames: state.frames, played};
    }
    previous = state;
    if (now - lastProgress > 18000)
      throw Error("Continuous playback stalled: " + JSON.stringify({state, lastPlaying, ...media.snapshot()}));
    if (played >= seconds && state.ready >= 3 && now - lastProgress < 2000 && media.snapshot().bytes > 0) {
      console.log("Continuous playback passed:", JSON.stringify({state, played, ...media.snapshot()}));
      return;
    }
    await delay(500);
  }
  throw Error(`Player did not play ${seconds} seconds at the requested quality`);
}

async function trial() {
  const url = new URL(process.argv[2]);
  if (url.origin !== "https://www.youtube.com" || url.pathname !== "/watch")
    throw new Error("Expected a YouTube watch URL for a long non-live video");
  let watchSeconds = 0, seekSeconds = 0, quality;
  for (const arg of process.argv.slice(3)) {
    if (!seekSeconds && !watchSeconds && /^--watch(?:=[1-9]\d*)?$/.test(arg)) {
      watchSeconds = arg === "--watch" ? 90 : Number(arg.slice("--watch=".length));
      if (!Number.isSafeInteger(watchSeconds)) throw new Error("Invalid watch duration");
    } else if (!seekSeconds && !watchSeconds && /^--seek=[1-9]\d*$/.test(arg)) {
      seekSeconds = Number(arg.slice("--seek=".length));
      if (!Number.isSafeInteger(seekSeconds)) throw new Error("Invalid seek target");
    } else if (!quality && /^\d+p$/.test(arg)) {
      quality = arg;
    } else {
      throw new Error("Expected optional quality (1440p), and either --watch[=SECONDS] or --seek=SECONDS");
    }
  }
  const height = quality ? Number.parseInt(quality, 10) : 0;
  await requireCudy();
  const { chromium } = require("playwright");
  // Use Playwright's separate Chrome for Testing, never the user's Chrome bundle or profile.
  const executablePath = process.env.CHROME_FOR_TESTING || chromium.executablePath();
  if (!executablePath.endsWith("/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"))
    throw new Error("Use a separate Chrome for Testing installation");
  const browser = await chromium.launch({ executablePath, headless: false, ignoreDefaultArgs: ["--enable-automation"], args: ["--no-proxy-server", "--mute-audio",
    "--autoplay-policy=no-user-gesture-required", "--disable-blink-features=AutomationControlled"] });
  try {
    const page = await browser.newPage({locale: "en-US"});
    const session = await page.context().newCDPSession(page);
    await session.send("Network.enable");
    await session.send("Network.setCacheDisabled", {cacheDisabled: true});
    const media = observeMedia(session);
    const video = page.locator("video").first();
    await page.goto(url.href, {waitUntil:"commit",timeout:30000});
    await waitForFirstFrame(page, url.searchParams.get("v"), media);
    if (quality) {
      await page.locator(".ytp-settings-button").click();
      await page.getByRole("menuitem").filter({hasText:/Quality/}).click();
      await page.getByRole("menuitemradio").filter({hasText:quality}).first().click();
      const deadline = Date.now() + 25000;
      while (!matchesQuality(await video.evaluate(readPlayer), height)) {
        if (Date.now() >= deadline) throw Error("Did not reach " + quality + ": " + JSON.stringify(media.snapshot()));
        await delay(250);
      }
    }
    if (watchSeconds) {
      await watchContinuously(page, media, height, watchSeconds);
      return;
    }
    for (const key of seekSeconds ? [null] : ["6","9","2"]) {
      const before = await video.evaluate(readPlayer);
      before.target = seekSeconds || before.duration * Number(key) / 10;
      if (!Number.isFinite(before.duration) || before.target + 2 >= before.duration)
        throw new Error("Seek target must allow at least two seconds of playback");
      if (!Number.isFinite(before.target) || before.buffered.some(([a,b]) => a <= before.target && before.target <= b))
        throw new Error("Choose a longer video: seek must leave the current buffer");
      await page.locator("#movie_player").focus();
      media.reset();
      const started = Date.now();
      if (key) await page.keyboard.press(key);
      else await video.evaluate((v, seconds) => { v.currentTime = seconds; }, seekSeconds);
      for (;;) {
        const state = await video.evaluate(readPlayer);
        const metrics = media.snapshot();
        if (state.time >= before.target + 2 && state.time < before.target + 25 &&
            state.ready >= 3 && !state.seeking && matchesQuality(state, height) &&
            state.frames > before.frames + 12 && metrics.bytes > 0) {
          console.log("Seek to %ds: resumed in %ss", Math.floor(before.target),
            ((Date.now()-started)/1000).toFixed(1), JSON.stringify({state, ...metrics}));
          break;
        }
        if (Date.now()-started > 25000) throw new Error(
          "Seek to " + before.target.toFixed(1) + "s stalled: " + JSON.stringify({state, ...metrics}));
        await delay(250);
      }
    }
  } finally { await browser.close(); }
}
module.exports = { playbackWindow, observeMedia, waitForFirstFrame };
if (require.main === module) trial().catch(e => { console.error(e.message); process.exitCode = 1; });
