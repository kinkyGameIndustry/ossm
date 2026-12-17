import { sha256 } from "./ossm-secure.js";
// The viewer is served over HTTP. Use the same SHA-256 as the encrypted
// connection, including on phones where crypto.subtle needs HTTPS.

const repo = "kinkyGameIndustry/ossm";
const $ = id => document.getElementById(id);
const text = (id, value) => { $(id).textContent = value; };
const hex = data => Array.from(data, x => x.toString(16).padStart(2, "0")).join("");
function newer(next, current) {
  if (![next,current].every(v => /^\d+\.\d+\.\d+$/.test(v))) return false;
  const old = current.split(".").map(Number);
  const delta = next.split(".").map((n,i) => Number(n) - old[i]);
  return delta.find(n => n !== 0) > 0;
}

// ESP app descriptor. Reject merged USB images and wrong targets before
// asking the machine to stop. The firmware repeats the checks on receipt.
export function inspectImage(bytes, fw, release) {
  if (!fw?.update || bytes.length < 112 || bytes.length > fw.capacity)
    throw Error("This file does not fit in the OTA partition.");
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  if (bytes[0] !== 0xe9 || view.getUint16(12,true) !== 9 || view.getUint32(32,true) !== 0xabcd5432)
    throw Error("Choose the ESP32-S3 file that ends in -ota.bin.");
  const field = offset => new TextDecoder().decode(bytes.subarray(offset,offset+32)).split("\0")[0];
  const version = field(48), variant = field(80);
  if (variant !== fw.variant) throw Error("This file is for a different board.");
  if (!newer(version,fw.version)) throw Error("Choose a newer firmware version.");
  const hash = hex(sha256(bytes));
  if (release?.version === version && release.digest && release.digest !== "sha256:"+hash)
    throw Error("The SHA-256 does not match the GitHub release.");
  return {bytes, version, variant, hash};
}

export function setupUpdates(S, send, redraw) {
  let phase = "", timeout, image, release, checking = false, previous, hadControl;
  const message = value => text("updateStatus",value);
  function render() {
    const fw = S.connected && S.info.firmware;
    if (previous !== fw) {
      previous = fw;
      release = null;
      $("download").hidden = true;
      text("release","");
      if (!phase) {
        image = null;
        $("file").value = "";
        message(fw?.rolledBack ? "The previous update was rolled back." : "");
      }
    }
    if (hadControl !== S.control && !phase) {
      hadControl = S.control;
      if (!fw?.rolledBack) message(image ? "Selected for "+image.variant+" · v"+image.version : "");
    }
    text("board", fw ? fw.variant+" · firmware v"+fw.version : "No firmware information available.");
    $("check").disabled = !!phase || !fw || checking;
    $("file").disabled = !!phase || !fw?.update;
    $("install").disabled = !!phase || checking || !S.control || !S.status || !fw?.update || !image;
    $("close").disabled = !!phase;
    if (!phase && !$("updateStatus").textContent) {
      message(!fw ? "Connect to the OSSM first." : !fw.update ? "OTA is not available on this board." :
        !S.control ? "Unlock controls in Live to install." : "Select an -ota.bin file.");
    }
  }
  $("check").onclick = async () => {
    const fw = S.info.firmware;
    checking = true;
    render();
    text("release","Checking GitHub…");
    $("download").hidden = true;
    try {
      const result = await fetch("https://api.github.com/repos/"+repo+"/releases/latest",
        {credentials:"omit",referrerPolicy:"no-referrer",signal:AbortSignal.timeout(15000)});
      if (!result.ok) throw Error();
      const data = await result.json();
      if (fw !== S.info.firmware || !S.connected) return;
      const version = data.tag_name.replace(/^v/,"");
      if (!/^\d+\.\d+\.\d+$/.test(version)) throw Error();
      const name = "ossm-v"+version+"-"+fw.variant+"-ota.bin";
      const asset = data.assets.find(a=>a.name===name);
      if (!newer(version,fw.version)) {
        text("release","No newer version. The latest release on GitHub is v"+version+".");
      } else if (!asset) {
        text("release","Version "+version+" has no OTA file for this board.");
      } else {
        release = {version,digest:asset.digest};
        text("release","v"+version+" available. Download the file and select it below.");
        $("download").href = "https://github.com/"+repo+"/releases/download/"+encodeURIComponent(data.tag_name)+"/"+name;
        $("download").hidden = false;
        if (image) selectFile();
      }
    } catch {
      text("release","GitHub is not reachable. Check your internet connection or choose a local file.");
    } finally { checking = false; render(); }
  };
  async function selectFile() {
    const file = $("file").files[0], fw = S.info.firmware;
    image = null;
    render();
    if (!file || !fw?.update) return;
    try {
      if (file.size > fw.capacity) throw Error("File too large for OTA.");
      const bytes = new Uint8Array(await file.arrayBuffer());
      if (file !== $("file").files[0] || fw !== S.info.firmware || !S.connected) return;
      image = inspectImage(bytes,fw,release);
      message("Selected for "+image.variant+" · v"+image.version+
        (S.control ? "" : ". Unlock controls in Live first."));
    } catch (e) { message(e.message); }
    render();
  }
  $("file").onchange = selectFile;
  function finish(reason) {
    clearTimeout(timeout);
    phase = "";
    image = null;
    $("file").value = "";
    message(reason);
    redraw();
  }
  function wait(next, ms, description) {
    clearTimeout(timeout);
    phase = next;
    message(description);
    timeout = setTimeout(()=>finish("No confirmation received. Check the connection and firmware version."),ms);
    redraw();
  }
  $("sheet").oncancel = event => { if (phase) event.preventDefault(); };
  $("install").onclick = () => {
    if ($("install").disabled || checking || image.variant !== S.info.firmware.variant) return;
    if (!confirm("Stop the motor and install v"+image.version+" on "+image.variant+"? The OSSM will restart.")) return;
    wait("stop",15000,"Waiting for the motor to turn off…");
    send({type:"stop"});
  };
  function status() {
    if (phase === "restart" && S.connected && S.info.firmware?.version === image.version) {
      finish("Firmware v"+image.version+" active. Reloading the page.");
      location.reload();
    } else if (phase === "stop" && S.control && S.status.control === "you" && S.status.motor === "disabled") {
      wait("token",8000,"Preparing OTA…");
      send({type:"update",size:image.bytes.length,sha256:image.hash});
    }
  }
  async function reply(m) {
    if (phase !== "token") return;
    if (!m.ok || !/^[0-9a-f]{32}$/i.test(m.token) || !S.control || S.status?.motor !== "disabled") {
      finish("Update refused · "+(m.reason || "Check the motor status."));
      return;
    }
    wait("upload",155000,"Sending and verifying firmware. Keep the power on.");
    try {
      const response = await fetch("/update?token="+m.token, {
        method:"POST",body:image.bytes,headers:{"Content-Type":"application/octet-stream"},
        redirect:"error",signal:AbortSignal.timeout(150000)
      });
      const result = await response.json();
      if (!response.ok || !result.ok) return finish("Update refused · "+(result.reason || response.status));
      wait("restart",120000,"Upload complete. Waiting for the restart…");
    } catch {
      finish("Upload not confirmed. Check the version once the OSSM is connected again.");
    }
  }
  return {render, status, reply, get busy(){return !!phase;}, disconnect(){
    if (phase === "stop" || phase === "token") finish("Connection lost before the upload.");
  }};
}
