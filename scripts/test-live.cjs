// Run with Playwright available to Node after cargo test -p web-telemetry.
// Pass the generated index.html to exercise the exact firmware bundle.
const {chromium} = require("playwright");
const {spawn} = require("node:child_process");
const assert = require("node:assert/strict");
const {resolve} = require("node:path");
const {pathToFileURL} = require("node:url");
const {once} = require("node:events");
const key = "A".repeat(43), url = "http://127.0.0.1:18796/";

async function live(browser, fixed) {
  const page = await browser.newPage({viewport:{width:360,height:640},hasTouch:true,isMobile:true});
  page.setDefaultTimeout(5000);
  const errors = [], requests = [];
  page.on("pageerror", e => { errors.push(e); console.error(e); });
  page.on("request", r => requests.push(new URL(r.url()).pathname));
  const bundle = process.argv[2] !== "--fixed-code" && process.argv[2];
  if (bundle) await page.route(url, route =>
    route.fulfill({path:resolve(bundle),contentType:"text/html"}));
  const click = id => page.locator("#"+id).tap();
  const fill = (id, value) => page.fill("#"+id, value);
  const visible = id => page.waitForSelector("#"+id+":visible");
  const saved = () => page.evaluate(() => localStorage.getItem("ossm-code"));
  await page.goto(url+"#key="+key+"&code=123456&setup=1");
  if (fixed) {
    await visible("stop");
    await click("options");
    await visible("fixedPin");
    assert(await page.isHidden("#changePin"));
    assert.deepEqual(errors,[]);
    console.log("Fixed PIN build passed");
    return;
  }
  await visible("repeatPin");
  assert.equal(page.url(),url);
  assert.equal(await saved(),null);
  if (bundle) assert.deepEqual(requests, ["/"]);
  assert(!requests.some(r => r.includes("trajectory")));
  await fill("pin","000032");
  await fill("repeatPin","000033");
  await click("accessSubmit");
  await page.waitForSelector("#accessMessage:text('do not match')");
  await fill("repeatPin","000032");
  await click("remember");
  await click("accessSubmit");
  await page.waitForSelector("#accessMessage:text('Stop the OSSM')");
  assert.equal(await saved(),null);
  await click("sheetStop");
  await page.waitForSelector("#sheetStop",{state:"hidden"});
  await click("accessSubmit");
  await page.waitForSelector("#sheet",{state:"hidden"});
  assert.equal(await saved(),"000032");
  await page.reload();
  await visible("stop");
  await click("toggle");
  await page.waitForSelector("#state:text('Moving')");
  await click("toggle");
  await page.waitForSelector("#state:text('Paused')");
  await page.waitForSelector("#toggle:text('Resume')");
  await page.selectOption("#pattern","1");
  await page.waitForSelector("#toggle:text('Start')");
  // Allow another state message from the mock to arrive before starting.
  await page.waitForTimeout(500);
  assert.equal(await page.textContent("#state"), "Paused");
  assert.equal(await page.inputValue("#pattern"), "1");
  await click("toggle");
  await page.waitForSelector("#state:text('Moving')");
  assert.equal(await page.inputValue("#pattern"), "1");
  await click("stop");
  await page.waitForSelector("#state:text('Stopped')");
  await click("options");
  await click("tracking");
  await page.fill("#trackingPanel input[name=speed]","15");
  await page.fill("#trackingPanel input[name=output]","40");
  await click("applyTracking");
  await page.waitForSelector("#trackingMessage:text('Applied')");
  await click("close");
  await page.reload();
  await visible("stop");
  await click("options");
  await click("tracking");
  assert.equal(await page.inputValue("#trackingPanel input[name=speed]"),"15");
  await click("close");
  const maxSpeed = () => page.getAttribute("#speed","max");
  await page.selectOption("#pattern",{label:"Torque"});
  assert.equal(await maxSpeed(),"31");
  assert.match(await page.textContent("#speedVal"),/max. 31%/);
  assert.match(await page.textContent("#sensationVal"),/output 40%/);
  assert.equal(await page.textContent("#sensationName"),"Force");
  assert.equal(await page.getAttribute("#sensation","aria-label"),"Force");
  await page.selectOption("#pattern",{label:"Stop'n'Go"});
  assert.equal(await page.textContent("#sensationName"),"Pause length");
  await page.selectOption("#pattern",{label:"Simple Stroke"});
  assert.equal(await maxSpeed(),"100");
  assert.equal(await page.textContent("#sensationName"),"Sensation (no effect)");
  assert(await page.locator(".fader:has(#sensation)").evaluate(el=>el.classList.contains("inert")));
  await click("preview");
  await page.waitForFunction(() => /^\d/.test(document.querySelector("#stN").textContent));
  await page.selectOption("#pattern",{label:"Torque"});
  assert.equal(await maxSpeed(),"31");
  const sensation = value => page.locator("#sensation").evaluate((el,v)=>{
    el.value=v; el.dispatchEvent(new Event("input"));
  },value);
  await sensation(-50);
  assert.equal(await maxSpeed(),"25");
  assert.equal(await page.textContent("#sensationVal"),"25%");
  assert.equal(await page.inputValue("#speed"),"25");
  await sensation(100);
  assert.equal(await maxSpeed(),"31");
  assert.equal(await page.inputValue("#speed"),"25");
  await sensation(-100);
  assert.equal(await maxSpeed(),"0");
  assert(await page.isDisabled("#speed"));
  const shows = async (pattern, name, value) => {
    await page.selectOption("#pattern",{label:pattern});
    assert.equal(await page.textContent("#sensationName"),name);
    assert.equal(await page.textContent("#sensationVal"),value);
  };
  await sensation(50);
  await shows("Deeper","Steps","17 steps");
  await shows("Stutter","Steps & vibration","20 steps");
  await shows("Stop'n'Go","Pause length","7.5 s");
  await shows("Half'n'Half","In/out speed ratio","+50% · in faster");
  await shows("Knot","Knot position","70%");
  await sensation(-100);
  await shows("Torque","Force","0%");
  await page.selectOption("#pattern",{label:"Simple Stroke"});
  assert.equal(await maxSpeed(),"100");
  assert(await page.isEnabled("#speed"));
  await click("graphs");
  await visible("expChart");
  await click("close");
  await click("debug");
  await visible("stN");
  assert.equal(requests.filter(r=>r.endsWith(".wasm")).length,1);
  await click("close");
  await click("live");
  await click("options");
  await click("changePin");
  await fill("pin","234567");
  await fill("repeatPin","234567");
  await click("remember");
  await click("accessSubmit");
  await page.waitForSelector("#sheet",{state:"hidden"});
  assert.equal(await saved(),null);
  await page.reload();
  await page.waitForSelector("#conn.on");
  await click("ctrlBtn");
  await fill("pin","000032");
  await click("accessSubmit");
  await page.waitForSelector("#accessMessage:text('Wrong PIN')");
  await fill("pin","234567");
  await click("accessSubmit");
  await visible("stop");
  await click("options");
  page.once("dialog", dialog => dialog.accept());
  await click("forget");
  await visible("accessKey");
  assert.equal(await page.evaluate(()=>localStorage.getItem("ossm-key")),null);
  await fill("accessKey","invalid");
  await click("accessSubmit");
  await page.waitForSelector("#accessMessage:text('Check the pairing')");
  await fill("accessKey","B".repeat(43));
  await click("accessSubmit");
  await page.waitForSelector("#accessMessage:text('does not match')");
  await fill("accessKey",url+"#key="+key+"&code=234567");
  await click("accessSubmit");
  await visible("stop");
  await page.goto(url+"?qr#key="+key+"&code=234567");
  await visible("stop");
  assert.equal(await saved(),"234567");
  assert.deepEqual(errors,[]);
  await page.close();
  console.log("Live, lazy Preview, setup, PIN changes, reconnect, forget and QR passed");
}

async function setup(browser) {
  const page = await browser.newPage();
  page.setDefaultTimeout(5000);
  const file = pathToFileURL(resolve("ossm/crates/web-telemetry/assets/ossm-setup.html")).href;
  await page.addInitScript(key => {
    const bytes = text => new TextEncoder().encode(text);
    const port = {
      async open(){}, async close(){},
      readable: new ReadableStream({start(controller){
        for (const chunk of ["WebSocket access ", "key: "+key+"\nControl co","de: 123456\n"])
          controller.enqueue(bytes(chunk));
      }})
    };
    Object.defineProperty(navigator,"serial",{value:{requestPort:async()=>port}});
    const device = new EventTarget();
    device.gatt = {connect: async()=>({getPrimaryService:async()=>({
      getCharacteristic:async id=>({
        readValue:async()=>new DataView(bytes(id.includes("-4030-")?key:"123456").buffer),
        writeValueWithResponse:async data=>{window.wifi=[...data];}
      })
    })}),disconnect(){}};
    Object.defineProperty(navigator,"bluetooth",{value:{requestDevice:async()=>device}});
  }, key);
  for (const method of ["usb","ble"]) {
    await page.goto(file);
    await page.click("#"+method);
    await page.waitForSelector("#result:visible");
    assert.equal(await page.textContent("#pin"),"123456");
    if (method === "ble") {
      await page.click("#wifi summary");
      await page.fill("#ssid","Tést");
      await page.fill("#password","pass1234");
      await page.click("#network button");
      assert.deepEqual(await page.evaluate(()=>window.wifi),[1,1,5,...Buffer.from("Tést"),8,...Buffer.from("pass1234")]);
    }
    await page.route("http://ossm.local/**",route=>route.fulfill({contentType:"text/html",body:"mock"}));
    await page.click("#go");
    await page.waitForURL("http://ossm.local/#key="+key+"&code=123456&setup=1");
  }
  console.log("USB boot log, Bluetooth pairing, Wi-Fi payload and setup link passed with mock devices");
}
(async () => {
  const fixed = process.argv.includes("--fixed-code");
  const mock = spawn("python3",["-u","scripts/telemetry-mock.py","--port","18796","--key",key,...(fixed?["--fixed-code"]:[])],
    {stdio:["ignore","pipe","inherit"]});
  let browser;
  try {
    await Promise.race([once(mock.stdout,"data"),once(mock,"exit").then(()=>{throw Error("Mock failed to start");})]);
    browser = await chromium.launch();
    await live(browser, fixed);
    if (!fixed) await setup(browser);
  } finally { mock.kill(); await browser?.close(); }
})().catch(err=>{console.error(err); process.exitCode=1;});
