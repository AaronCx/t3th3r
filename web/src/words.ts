/** What the page says. The first sentence is large. */
export interface Said {
  title: string;
  text?: string;
  command?: string;
}

const NEW_CODE = {
  how: 'Run this command on the computer with the hub. It prints a link. Open that link in this browser:',
  command: 't3th3r hub pair --viewer',
};

export const STARTED: Said = { title: 'The hub is running.' };
export const QUESTION: Said = {
  title: 'Pair this browser with the hub?',
  text: 'It can then read the names, the hardware, the newest readings and the last 7 days of all your machines, '
    + 'and your price of electricity.',
};
export const ANSWERLESS: Said = {
  title: 'The hub does not answer.',
  text: 'Check that it runs and that Tailscale is on. Then reload this page.',
};

/** The status of the answer to the code, or null without a code, and of the one to the question for
 * the machines. */
export function answered(code: number | null, seen: number): Said {
  if (seen === 200) {
    return { title: 'This browser is paired.', text: 'The dashboard comes next.' };
  }
  if (seen !== 401) {
    return { title: `The hub reported an error (${seen}).`, text: 'Reload this page to try again.' };
  }
  const { how, command } = NEW_CODE;
  switch (code) {
    case null:
      return { title: 'This browser is not paired.', text: how, command };
    case 200:
      return {
        title: 'This browser did not keep the cookie of the hub.',
        text: `Allow cookies for this page first. ${how}`,
        command,
      };
    case 403:
      return { title: 'This code is wrong, too old or used already.', text: how, command };
    default:
      return { title: `The hub reported an error (${code}) and did not pair this browser.`, text: how, command };
  }
}
