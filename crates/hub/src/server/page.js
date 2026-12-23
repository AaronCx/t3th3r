"use strict";

const NEW_CODE = "t3th3r hub pair --viewer";
const HOW = "Run this command on the computer with the hub. It prints a link. Open that link in this browser:";
const QUESTION = "Pair this browser with the hub? "
  + "It can then read the names, the hardware and the newest readings of all your machines.";
const button = document.querySelector("button");
// Goes up when another link is opened in this tab. A late answer for the last one is then old.
let starts = 0;

function say(text, command = "") {
  document.getElementById("text").textContent = text;
  document.getElementById("command").textContent = command;
}

// The link from "hub pair --viewer" has the code behind the #, so that it is in no log.
async function useCode(code) {
  // Leave the mode as it is. With "same-origin" Firefox and WebKit send "Origin: null", because of the
  // referrer policy of this page, and the hub refuses that.
  const answer = await fetch("/t3th3r/v1/pair/viewer", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ code }),
  });
  // The code works only once, so nobody needs it in the address any more.
  if (location.hash.slice(1) === code) {
    history.replaceState(null, "", "/");
  }
  return answer.status;
}

async function look(code) {
  const own = starts;
  // A second click would be a wrong guess.
  button.hidden = true;
  try {
    const paired = code ? await useCode(code) : 0;
    // Also after a wrong code, because this browser can be paired already.
    const { status } = await fetch("/t3th3r/v1/devices");
    if (own !== starts) {
      return;
    }
    if (status === 200) {
      say("This browser is paired. The dashboard comes next.");
    } else if (status !== 401) {
      say(`The hub reported an error (${status}). Reload this page to try again.`);
    } else if (paired === 0) {
      say(`This browser is not paired. ${HOW}`, NEW_CODE);
    } else if (paired === 200) {
      say(`This browser did not keep the cookie of the hub. Allow cookies for this page first. ${HOW}`, NEW_CODE);
    } else if (paired === 403) {
      say(`This code is wrong, too old or used already. ${HOW}`, NEW_CODE);
    } else {
      say(`The hub reported an error (${paired}) and did not pair this browser. ${HOW}`, NEW_CODE);
    }
  } catch {
    if (own === starts) {
      say("The hub does not answer. Check that it runs and that Tailscale is on. Then reload this page.");
    }
  }
}

// Every website can open this page with a wrong code, again and again, and five of them cancel all
// codes. So the page uses a code only after a click.
function start() {
  starts += 1;
  if (location.hash.length > 1) {
    say(QUESTION);
    button.hidden = false;
  } else {
    look("");
  }
}

button.addEventListener("click", () => look(location.hash.slice(1)));
// A link that is opened in the same tab only changes what is behind the #.
addEventListener("hashchange", start);
start();
