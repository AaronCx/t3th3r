# The color themes

[The page of the hub](../README.md#color-themes) and [the view in the terminal](../README.md#color-themes-in-the-terminal) have the same twelve color themes. Nine of them use the colors of themes for code editors. Their authors have nothing to do with T3TH3R. The names only say where the colors come from.

**This page says whose colors they are.** The values themselves are in `web/src/page.css`, one rule for each theme. `crates/agent/src/view/schemes.rs` has them again for the terminal, and a test compares the two.

## Where the colors come from

All nine have the MIT license. Each link leads to the state of the files from which the colors are.

| Theme | The colors of | Copyright line |
| --- | --- | --- |
| Dark Modern | [microsoft/vscode](https://github.com/microsoft/vscode/tree/bec937b615796a34883bad40427d3127aabb484d) | Copyright (c) 2015 - present Microsoft Corporation |
| Dracula | [dracula/dracula-theme](https://github.com/dracula/dracula-theme/tree/f7dd2bb6a8a35637a398e8a8a3a0bab5174aa18d) | Copyright (c) 2023 Dracula Theme |
| | [dracula/visual-studio-code](https://github.com/dracula/visual-studio-code/tree/b50e62e320906d5f57a8bf05fd6ddf23b890d6dd), for the color behind the page and the one of an alert | Copyright (c) 2016 Dracula Theme |
| Night Owl | [sdras/night-owl-vscode-theme](https://github.com/sdras/night-owl-vscode-theme/tree/cc291eba7976b20d7c66bde6883c27b902196b07) | Copyright (c) 2018 Sarah Drasner |
| One Dark | [atom/one-dark-syntax](https://github.com/atom/one-dark-syntax/tree/9c96f4454362267ac45322063e193ccf9d2debb1) | Copyright (c) 2016 GitHub Inc. |
| | [atom/one-dark-ui](https://github.com/atom/one-dark-ui/tree/18c2143d41e17b337fff6dc7024562c4d999be17), for the grounds and the text | Copyright (c) 2014 GitHub Inc. |
| Tokyo Night | [tokyo-night/tokyo-night-vscode-theme](https://github.com/tokyo-night/tokyo-night-vscode-theme/tree/7c0f11eaef322f293621ca7befe462214b7ea468) | Copyright (c) 2018-present Enkia |
| Gruvbox Dark | [morhetz/gruvbox](https://github.com/morhetz/gruvbox/tree/ef8864bb42bf244f0295d1c5a403b27e3d139695) by Pavel Pertsev | There is none. The README says "MIT/X11" and `package.json` says "MIT". |
| Catppuccin Mocha | [catppuccin/palette](https://github.com/catppuccin/palette/tree/07d02aa110ef9eb7e7427afca5c73ba9cf7f8ebd) | Copyright (c) 2021 Catppuccin |
| Light Modern | [microsoft/vscode](https://github.com/microsoft/vscode/tree/bec937b615796a34883bad40427d3127aabb484d) | Copyright (c) 2015 - present Microsoft Corporation |
| Flexoki Light | [kepano/flexoki](https://github.com/kepano/flexoki/tree/8d723bac4a9ac46adfdf99d42155286977aac72a), see [stephango.com/flexoki](https://stephango.com/flexoki) | Copyright (c) 2023 Steph Ango |

## What is ours

- **T3TH3R, Soft and Lime** are ours, with their names and all their colors.
- **What each color stands for** is our choice in every theme, for example green for the CPU.
- **The color of an alert** in Dark Modern, One Dark, Tokyo Night and Catppuccin Mocha. Their own orange or red was too pale, or too close to the color of a reading.
- **The quiet text** of Dracula, whose own one is too dark for small letters.
- **Heat and watts** in Light Modern, whose own colors for them are both brown.
- **The accent and the two text colors** of One Dark are worked out, because its files have only formulas for them.
- **Everything else is mixed** from the colors of the same theme: frames, stripes, the empty part of a bar, the keys, and often the links and the row that you have chosen.

A test checks every theme: small text has a contrast of at least 4.5 to 1, the bars have at least 3 to 1, and no two readings look alike. CPU, GPU, memory and an alert stay apart also for people who cannot tell red from green.

## In the terminal

`t3th3r watch` has the values of the page if the terminal can show 16 million colors. Four things are different:

- **The frame of a card and the VRAM** have a color of their own there, mixed from the colors of the theme.
- **With 256 colors** each color is one that the terminal has. We chose these by the same rules, not only by the smallest distance. All dark grounds become gray there, so Night Owl loses its dark blue, and the dark themes differ only by their bars, their text and their accent. RAM and VRAM look the same in some themes. In tmux over SSH, tmux chooses the colors instead, until you make [a small change](../README.md#color-themes-in-the-terminal).
- **Three contrasts are lower.** While the hub is silent, everything is pale, and the head of a list has at least 3.9 to 1. The graph of the watts in Flexoki Light has 2.4 to 1. With 256 colors, the word for memory in T3TH3R has 4.3 to 1 on every second row.
- **The line of `t3th3r status --line`** has no theme. It stands in tmux or in Claude Code, beside colors that are not ours.

## The MIT license

This text belongs to each copyright line above.

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
