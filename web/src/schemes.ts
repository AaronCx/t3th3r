// The color themes in the order of their list. page.css has their colors.

/** The first one is ''. */
export const SCHEMES: [id: string, name: string][] = [
  ['', 'T3TH3R'],
  ['soft', 'Soft'],
  ['dark-modern', 'Dark Modern'],
  ['dracula', 'Dracula'],
  ['night-owl', 'Night Owl'],
  ['one-dark', 'One Dark'],
  ['tokyo-night', 'Tokyo Night'],
  ['gruvbox-dark', 'Gruvbox Dark'],
  ['catppuccin-mocha', 'Catppuccin Mocha'],
  ['lime', 'Lime'],
  ['light-modern', 'Light Modern'],
  ['flexoki-light', 'Flexoki Light'],
];

export const schemeName = (scheme: string): string => SCHEMES.find(([id]) => id === scheme)![1];
