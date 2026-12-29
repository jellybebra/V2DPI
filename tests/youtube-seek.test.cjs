const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const test = require("node:test");
const { observeMedia, playbackWindow, waitForFirstFrame } = require("./youtube-seek.cjs");

test("startup requires a displayed frame from the requested video", async t => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "document");
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, "document", previous);
    else delete globalThis.document;
  });
  let id = "other", ad = false, dropped = 1;
  const video = {readyState:2, getVideoPlaybackQuality:() => ({totalVideoFrames:1, droppedVideoFrames:dropped})};
  const player = {querySelector:() => video, getVideoData:() => ({video_id:id}), classList:{contains:() => ad}};
  globalThis.document = {querySelector:() => player};
  await waitForFirstFrame({waitForFunction:async (check, target) => {
    assert.equal(check(target), false);
    id = target;
    assert.equal(check(target), false);
    dropped = 0;
    ad = true;
    assert.equal(check(target), false);
    ad = false;
    assert.equal(check(target), true);
  }}, "requested");
});

test("first-frame timeout lists unanswered requests without retaining signed URLs", async () => {
  const session = new EventEmitter();
  const media = observeMedia(session);
  const host = "rr7---sn-8ph2xajvh-3ggl.googlevideo.com";
  for (const id of ["cancelled", "pending"]) {
    session.emit("Network.requestWillBeSent", {requestId:id, timestamp:1,
      request:{url:"https://" + host + "/videoplayback?private=omit"}});
  }
  session.emit("Network.loadingFailed", {requestId:"cancelled", timestamp:6.4});
  const timeout = Object.assign(new Error("timeout"), {name:"TimeoutError"});
  const wait = error => waitForFirstFrame({waitForFunction:async () => { throw error; }}, "id", media);
  await assert.rejects(wait(timeout), error => {
    assert.match(error.message, /^No first frame after 25 seconds/);
    assert.doesNotMatch(error.message, /private|videoplayback/);
    assert.equal(error.cause, timeout);
    const report = JSON.parse(error.message.slice(error.message.indexOf("{")));
    assert.deepEqual(report.withoutSuccess, [host]);
    assert.deepEqual(report.hosts, []);
    assert.deepEqual(report.longestGap, {host, ms:5400, afterBytes:0});
    return true;
  });
  const other = new Error("browser closed");
  await assert.rejects(wait(other), error => error === other);
  media.reset();
  assert.equal(media.snapshot().withoutSuccess, undefined);
});

test("a link to 5:58 must actually play another 90 seconds at the requested height", () => {
  const watch = playbackWindow(1440);
  assert.equal(watch({time: 358, frames: 40, height: 720}, 0), 0);
  for (let i = 0; i <= 90; i++) {
    assert.equal(watch({time: 359 + i, frames: 100 + 60 * i, height: 1440}, 1000 + i * 1000), i);
  }
});

test("the 2160p menu can represent a 3840x1920 frame, but a label alone cannot confirm 4K", () => {
  const watch = playbackWindow(2160);
  const tick = (time, width, quality) => watch({time, frames:time * 30, width, height:1920, quality}, time * 1000);
  assert.equal(tick(1, 3840, "hd2160"), 0);
  assert.equal(tick(2, 3840, "hd2160"), 1);
  assert.equal(tick(3, 3840, "hd1440"), 0);
  assert.equal(tick(4, 1920, "hd2160"), 0);
  assert.equal(tick(5, 1920, "hd2160"), 0);
});

test("jumps, seeking, a new decoder and quality changes restart the observation", () => {
  const watch = playbackWindow(1440);
  const poll = (time, frames, at, height = 1440, seeking = false) =>
    watch({time, frames, height, seeking}, at);
  assert.equal(poll(10, 601, 0), 0);
  assert.equal(poll(358, 601, 500), 0);
  assert.equal(poll(359, 660, 1500), 1);
  assert.equal(poll(360, 720, 2500, 1440, true), 0);
  assert.equal(poll(361, 780, 3500), 0);
  assert.equal(poll(362, 840, 4500, 480), 0);
  assert.equal(poll(363, 900, 5500), 0);
  assert.equal(poll(364, 10, 6500), 0);
  assert.equal(poll(365, 10, 7500), 0);
});

test("a recovered stall cannot pass as uninterrupted playback", () => {
  const watch = playbackWindow(2160);
  const sample = (time, frames, at) => watch({time, frames, height: 2160}, at);
  assert.equal(sample(10, 100, 0), 0);
  assert.equal(sample(15, 400, 5000), 5); // delayed poll, player kept moving
  assert.equal(sample(15, 400, 6500), 5);
  assert.equal(sample(15, 400, 8000), 0);
  assert.equal(sample(16, 460, 9000), 1);
  assert.equal(sample(17, 460, 10000), 1); // audio clock alone is insufficient
  assert.equal(sample(20, 460, 13000), 0);
  assert.equal(sample(21, 520, 14000), 1);
  assert.equal(sample(21.5, 550, 18500), 0); // missed the pause between polls
});

test("measure silence per media request, including cancellations, without saving URLs", () => {
  const session = new EventEmitter();
  const media = observeMedia(session);
  const host = "rr6---sn-ug5onuxaxjvh-n8v6.googlevideo.com";
  const send = (method, timestamp, props) => session.emit("Network." + method,
    {requestId: "a", timestamp, ...props});
  const start = timestamp => send("requestWillBeSent", timestamp,
    {request: {url: "https://" + host + "/videoplayback?private=example"}});
  start(1);
  send("loadingFailed", 8.21);
  assert.deepEqual(media.snapshot().longestGap, {host, ms:7210, afterBytes:0});
  start(85);
  send("responseReceived", 85.1, {response:{status:200, protocol:"h2"}});
  send("dataReceived", 85.2, {dataLength:126377});
  send("dataReceived", 87, {dataLength:0});
  send("dataReceived", 93.94, {dataLength:4096});
  assert.deepEqual(media.snapshot().longestGap, {host, ms:8740, afterBytes:126377});
  assert.ok(!JSON.stringify(media.snapshot()).includes("private"));
  media.reset();
  send("loadingFailed", 125);
  assert.equal(media.snapshot().longestGap, undefined);
});

test("a late pre-seek response and tiny player replies cannot confirm a seek", () => {
  const session = new EventEmitter();
  const media = observeMedia(session);
  const host = "rr3---sn-8ph2xajvh-3ggl.googlevideo.com";
  const send = (method, requestId, props) => session.emit("Network." + method, {requestId, ...props});
  const begin = id => send("requestWillBeSent", id, {request:{url:"https://" + host + "/videoplayback?private=omit"}});
  const reply = id => send("responseReceived", id, {response:{status:200,protocol:"h2"}});
  const chunk = (id, dataLength) => send("dataReceived", id, {dataLength});
  begin("before");
  media.reset();
  reply("before");
  chunk("before", 65000);
  begin("small");
  reply("small");
  chunk("small", 171);
  send("loadingFinished", "small");
  send("requestWillBeSent", "qoe", {request:{url:"https://www.youtube.com/api/stats/qoe?error=ump.spsrejectfailure"}});
  assert.deepEqual(media.snapshot(), {hosts:[host], bytes:0, smallReplies:1, protocols:[],
    playerError:"ump.spsrejectfailure"});
  media.reset();
  send("requestWillBeSent", "report", {request:{url:"https://www.youtube.com/api/stats/qoe",
    postData:"error=11.017:ump.spsrejectfailure"}});
  assert.equal(media.snapshot().playerError, "ump.spsrejectfailure");
  media.reset();
  begin("media");
  reply("media");
  chunk("media", 10000);
  assert.equal(media.snapshot().bytes, 0);
  chunk("media", 8000);
  chunk("media", 3000);
  assert.deepEqual(media.snapshot(), {hosts:[host], bytes:21000, protocols:["h2"], smallReplies:0});
});
