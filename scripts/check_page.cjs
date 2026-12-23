// Run the script of the page of the hub without a browser and a hub. It checks what the page asks,
// when it uses the code of a link, and what it says.
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const vm = require("node:vm");

const folder = join(__dirname, "..", "crates", "hub", "src", "server");
const script = readFileSync(join(folder, "page.js"), "utf8");
const html = readFileSync(join(folder, "page.html"), "utf8");

const DEVICES = "GET /t3th3r/v1/devices";
const PAIR = "POST /t3th3r/v1/pair/viewer";
const HOW = "Run this command on the computer with the hub. It prints a link. Open that link in this browser:";
const COMMAND = "t3th3r hub pair --viewer";
const QUESTION = "Pair this browser with the hub? "
  + "It can then read the names, the hardware and the newest readings of all your machines.";

// Opens the page with this end of the address. The hub gives these answers, one after the other. A
// null means that it does not answer, and a promise is a late answer.
async function open(hash, answers) {
  const listeners = {};
  const elements = {};
  for (const [, id] of html.matchAll(/ id="([^"]+)"/g)) {
    elements[id] = { textContent: "" };
  }
  const button = {
    hidden: true,
    addEventListener: (_, act) => { button.act = act; },
  };
  const location = { hash };
  const page = { button, location, asked: [] };
  page.wait = () => new Promise((done) => { setImmediate(done); });
  page.follow = (next) => {
    location.hash = next;
    listeners.hashchange();
    return page.wait();
  };
  page.click = () => {
    assert.equal(button.hidden, false, "there is no button");
    button.act();
    return page.wait();
  };
  page.says = (text, command = "") => {
    assert.deepEqual([elements.text.textContent, elements.command.textContent], [text, command]);
  };
  vm.runInNewContext(script, {
    addEventListener: (name, act) => { listeners[name] = act; },
    document: {
      getElementById: (id) => elements[id],
      querySelector: (kind) => {
        assert.equal(kind, "button");
        return button;
      },
    },
    fetch: async (path, options = {}) => {
      const { method = "GET", ...rest } = options;
      page.asked.push(`${method} ${path}`);
      page.sent = JSON.parse(JSON.stringify(rest));
      const status = await answers.shift();
      assert.notEqual(status, undefined, `nobody expects ${method} ${path}`);
      if (status === null) throw new TypeError("no connection");
      return { status };
    },
    history: {
      replaceState: (_, title, path) => {
        assert.deepEqual([title, path], ["", "/"]);
        location.hash = "";
      },
    },
    location,
  });
  await page.wait();
  return page;
}

async function main() {
  // With an ID, a link of any website could put the focus on the button. The space bar is then a click.
  assert.match(html, /<button hidden>/);

  // Without a code the page only looks.
  for (const [status, ...expected] of [
    [200, "This browser is paired. The dashboard comes next."],
    [401, `This browser is not paired. ${HOW}`, COMMAND],
    [500, "The hub reported an error (500). Reload this page to try again."],
    [null, "The hub does not answer. Check that it runs and that Tailscale is on. Then reload this page."],
  ]) {
    const page = await open("", [status]);
    page.says(...expected);
    assert.deepEqual(page.asked, [DEVICES]);
    assert.deepEqual(page.sent, {});
    assert.equal(page.button.hidden, true);
  }

  // A link alone sends nothing, because every website can open one.
  for (const [paired, status, ...expected] of [
    [200, 200, "This browser is paired. The dashboard comes next."],
    [200, 401, `This browser did not keep the cookie of the hub. Allow cookies for this page first. ${HOW}`, COMMAND],
    [403, 401, `This code is wrong, too old or used already. ${HOW}`, COMMAND],
    [403, 200, "This browser is paired. The dashboard comes next."],
    [500, 401, `The hub reported an error (500) and did not pair this browser. ${HOW}`, COMMAND],
  ]) {
    const page = await open("#WDJBMJHT", [paired, status]);
    page.says(QUESTION);
    assert.deepEqual(page.asked, []);
    const click = page.click();
    // A second click would be a wrong guess.
    assert.equal(page.button.hidden, true);
    // Without a mode, because with "same-origin" Firefox and WebKit send no good Origin.
    assert.deepEqual(page.sent, { headers: { "Content-Type": "application/json" }, body: '{"code":"WDJBMJHT"}' });
    await click;
    assert.deepEqual(page.asked, [PAIR, DEVICES]);
    page.says(...expected);
    assert.equal(page.location.hash, "", "the code is still in the address");
    assert.equal(page.button.hidden, true);
  }

  // Without an answer the code stays, so that a reload can use it.
  const away = await open("#WDJBMJHT", [null]);
  await away.click();
  away.says("The hub does not answer. Check that it runs and that Tailscale is on. Then reload this page.");
  assert.equal(away.location.hash, "#WDJBMJHT");

  // Another link in the same tab does not load the page again. The page asks each time.
  const same = await open("", [200, 200, 200]);
  for (const code of ["BBBBBBBB", "CCCCCCCC", "WDJBMJHT"]) {
    await same.follow(`#${code}`);
    same.says(QUESTION);
  }
  assert.deepEqual(same.asked, [DEVICES]);
  await same.click();
  assert.deepEqual(same.asked, [DEVICES, PAIR, DEVICES]);

  // A late answer for the last link changes nothing on the page of the new one.
  for (const [hash, status] of [["", 401], ["", null], ["#BBBBBBBB", 403], ["#BBBBBBBB", null]]) {
    let arrive;
    const late = new Promise((done) => { arrive = done; });
    const page = await open(hash, hash ? [late, 401] : [late]);
    if (hash) await page.click();
    await page.follow("#WDJBMJHT");
    arrive(status);
    await page.wait();
    page.says(QUESTION);
    assert.equal(page.location.hash, "#WDJBMJHT");
    assert.equal(page.button.hidden, false);
  }
  process.stdout.write("The page asks before it uses a code, and all its texts are right.\n");
}

main();
