# T3TH3R

T3TH3R is an [MIT-licensed](LICENSE), local-first fleet monitor for people running models on their own machines. **The current build is a read-only Rust agent for one machine.** It prints hardware readings as JSON on macOS and Windows. It can also [run in the background](#run-it-in-the-background) all the time. If you [pair it with a hub](#pair-a-machine), it sends its readings there, and [the hub](#the-hub) stores the history of several machines. **It also sends the names of [the models that Ollama and LM Studio have loaded](#what-an-agent-sends) and, on Apple Silicon and on 64-bit Windows, of [the programs](#programs) that use the most,** unless you stop [the models](#send-no-names-of-models) or [the programs](#send-no-names-of-programs). [A paired browser](#pair-a-browser) shows [the newest readings of all machines, their last 5 minutes, their sums, the alerts, these models and these programs](#the-page) live. **The rest of the dashboard is not there yet.** An agent without a hub uses no network, and no agent needs elevated privileges. [`agent servers`](#model-servers-on-this-computer) lists the models that Ollama and LM Studio have loaded, and asks only this computer.

![The page of the hub in a wide window: the sums of all machines at the top, a card with a graph and the loaded models for each of three machines, and below them the table of their programs beside the details of one.](docs/images/page.png)

*The page of the hub. The machines, models, programs, readings and the price of 25 cents in this picture are invented.*

| Reading | macOS | Windows |
| --- | --- | --- |
| Machine | macOS version, model, processor name, laptop or desktop | Windows version, model, processor name, laptop or desktop |
| CPU | Busy percentage, logical and physical cores | Busy percentage, logical processors, physical cores |
| Memory | Physical, used (estimated), pressure, swap | Usable physical, used, page file use |
| GPU | Name, cores, non-OFF residency and the configured wired limit, on Apple Silicon | For each GPU: name, busiest engine, dedicated memory used and capacity, on supported WDDM hardware |
| Power in watts | The whole Mac and the GPU (estimated), on Apple Silicon. CPU, Neural Engine and the whole chip (all estimated), on base M1 to M4 with macOS 27 | Each NVIDIA GPU, with a current driver. Processor package and its cores (both estimated), where Windows offers the counters |
| Heat and fans | Thermal state. System fan speed, on Apple Silicon. Hottest CPU or GPU die sensor, on base M1 to M4 | For each GPU: main temperature and main fan speed, on supported WDDM hardware |
| Uptime | Yes | Yes |
| Programs | [The names](#programs), CPU usage and memory of the five that use the most of each, on Apple Silicon. You can [stop that](#send-no-names-of-programs) | The same, on 64-bit Windows |

On Linux the agent runs and prints a snapshot, but there are no readings in it yet.

Linux metrics, adapters for more model servers and for their speed, the rest of the fleet dashboard and optional local routing are planned. In the [M1 accuracy check](#m1-accuracy) the averages were within 5% of Activity Monitor and Task Manager, or within half of the last digit shown. Single CPU and GPU readings were not always.

## Goals

The plan is one dashboard that shows every machine you own, the models each one is serving and how much of your AI subscriptions you have used. **Most of this is planned.** Only the readings in the table above, the background agent, a hub with [a first page](#the-page) and [a look at Ollama and LM Studio](#model-servers-on-this-computer) exist today.

1. One install per machine, with no required setup on a local or Tailscale network. *Planned.*
2. Support for any inference server through adapters. *Begun: `agent servers` lists the models of Ollama and LM Studio, and a paired agent sends them to its hub, which gives them as JSON and shows them [on its page](#the-page) and [in the terminal](#watch-live).*
3. Apple Silicon and Windows as equals, with Linux close behind. *In progress on macOS and Windows. Linux is planned.*
4. Local hardware and cloud subscription usage side by side, read only through methods the vendors document. *Planned.*
5. A stable, versioned API that other tools can build on. *Planned.*

What should set it apart:

- **Any inference server** (begun). One adapter interface, starting with Ollama and LM Studio. llama.cpp, vLLM and oMLX follow.
- **Apple Silicon and Windows as equals** (in progress). Each system gets its own native collectors, not a Linux tool ported later.
- **Local and subscription usage together** (planned). Claude and ChatGPT plan limits and API spending appear beside local tokens per second and watts.
- **Cost per million tokens** (planned). Power use times your electricity rate, divided by tokens produced, for each machine and model. You can compare it with API list prices.

Usage inside the Claude and ChatGPT apps has no documented API, so T3TH3R can only show what Claude Code and Codex report.

## Build and run

From the repository root, use stable Rust with edition 2024 support and a C compiler, which builds SQLite for the hub. These commands run the source checkout.

```sh
cargo build --locked -j 1
cargo run --locked -- agent --once --json
cargo run --locked -- agent --count 60 --json
cargo run --locked -- schema
```

- `--once` writes one snapshot to stdout and exits.
- `--count N` takes 1 to 3600 samples in one process, one each second, sharing startup costs across the series. Use it in place of `--once`. The example emits 60 newline-delimited JSON objects and flushes each one as soon as it is ready.
- `--programs` with `--once` or `--count` adds [the programs that use the most](#programs) to each snapshot, on Apple Silicon and on 64-bit Windows. It can stand once, at any place after `agent`.
- `--servers` with `--once` adds [the model servers of this computer](#model-servers-in-a-snapshot) and their loaded models. The names of models can say what you work on, so keep the output private.
- `schema` prints the JSON Schema of one snapshot. It explains every reading, and it accepts fields, sources and reasons that a later version adds.

The first read only begins the windows, so the first output comes about one second after the setup. From then on the agent takes one sample each second, counted from the first read, and never waits inside one. **Each rate covers the time since the sample before, so the windows touch.** If a sample begins late, or if it or its output takes too long, the agent goes on at a later second and does not make up for the skipped ones. It stops on an output error. The count limits the number of samples, not the time.

Sources that take long to open stay open for the whole run. If one fails in three samples in a row, the agent closes it and opens it again. It waits at least a minute between two openings, then twice as long each time, up to one hour. So a counter that is missing right after sign-in can still appear later. A read that only takes too long, because every processor is busy, does not count as a failure. Opening again needs much more computing than a read, so on a busy computer it could cost several samples.

With `--once` and `--count` the agent stores and sends nothing. The background agent keeps [a small log](#the-log) without readings, and it sends snapshots only to [the hub that you paired it with](#what-an-agent-sends). **A snapshot names your hardware:** the model of the computer, the processor and the GPUs, the system version and, on Windows, the PCI address of each GPU. It has no computer name, account, serial number or network data. **What a paired agent sends also has [the names of up to ten programs](#programs) with their CPU usage and memory:** five by CPU and five by memory. It has no arguments, paths, window titles or names of documents. You can [stop these names](#send-no-names-of-programs). With `--once` and `--count` they are there only if you ask with `--programs`. **A paired agent also sends the names of the models that Ollama and LM Studio have loaded,** and such a name can contain an account name or the address of a private registry. You can [stop these too](#send-no-names-of-models). With `--once` they are there only if you ask with `--servers`. The `run_id` of a snapshot is random and new at every start. The clocks still show when the machine was last started, so outputs of the same machine can be matched. Readings and timestamps can still reveal patterns of activity. Keep any redirected output private.

## Model servers on this computer

`agent servers` looks once for a model server on this computer. It says which models are loaded and how many are on the disk. **So far it knows only Ollama, and LM Studio from version 0.4.0 on.** It works on macOS, Windows and Linux.

```sh
cargo run --locked -- agent servers
```

```
Ollama 0.40.26, port 11434

Loaded now: 2 models
  llama3.2:3b
    Memory:  —
    Context: up to 4,096 tokens
  gemma3:4b-mlx
    Memory:  4.2 GB
    Context: up to 131,072 tokens
"—": this version of Ollama does not say
reliably how much memory that model takes.
On disk: 5 models

LM Studio, port 1234

Loaded now: 1 model
  example/example-chat-8b
    Memory:  not reported
    Context: up to 16,384 tokens
On disk: 3 models
```

- **Loaded now** means that the model is in memory. Some versions of Ollama also list one that is still loading.
- **Context** is the most text that the model can take into account at once, counted in tokens, which are pieces of words. It is a limit, not what is in use.
- **`—` at the memory** means that this version of Ollama does not say it reliably. Most models are in the format GGUF, and they have a number only from version 0.41 on, which is a test version so far. Versions 0.30 to 0.40 can report far too little for them, and older ones only estimate it for many. Models in the format MLX have a number from version 0.33 on. `ollama ps` shows slightly other numbers, because it counts 1 GB as 1,000 MB, and T3TH3R as 1,024 MB.
- **In the cloud** are models that Ollama lists but that run on other computers. The line is there only if you have some.
- **Another port:** by itself it looks on port 11434, only for Ollama, and on port 1234, only for LM Studio **and only if that is installed for your account.** If yours uses another port, or the port of the other one, name it, for example `agent servers 11500`, or `agent servers 1234` for an Ollama that is there. On a port that you name it looks for both, but only this once.
- **LM Studio counts as installed** if `.lmstudio` or `.lmstudio-home-pointer` is in your home folder. The second one is a small file in which LM Studio keeps the place of its folder. T3TH3R only looks whether one of the two names is there, and opens neither. **Both can stay behind after you delete the app, and each of them alone still counts.** If neither is there, for example because your LM Studio belongs to another account, name its port, or put it on the list.
- **To keep another port on a list,** run `agent servers add 11500`, on macOS and Windows. [The background agent](#a-paired-agent-asks-by-itself) then asks it too, and so do `agent servers` without a port and `--once --servers`. They ask one port after the other, and one that hangs costs about 2 seconds. Up to 8 ports fit. `agent servers remove 11500` takes it away. On a port of the list it looks for both servers, also if it is 11434 or 1234. So `agent servers add 1234` makes the agent find an Ollama or the LM Studio of another account there, and after `agent servers remove 1234` it looks there only for LM Studio again, and only if that is installed for its own account. Run `add` and `remove` in the account of the agent, on a Mac without `sudo` and on Windows not as administrator. They ask no server themselves.
- **For a script:** `agent --once --json --servers` puts what it finds [into a snapshot](#model-servers-in-a-snapshot), from the same ports that `agent servers` asks without a port.

**LM Studio answers only while its server is on.** Switch it on in its Developer tab ("Start server"). If `agent servers` finds only Ollama, it says nothing about the port of LM Studio. LM Studio says neither its version nor how much memory a model takes. It lists a model as soon as it begins to load, and a second copy of a model has `:2` at its end. **It is not found if it has no model at all, or if it asks for a key** (Require Authentication). **With LM Link it also lists models that are on, or run on, your other computers, and does not say which.** They then count for this computer too. Whether each question also reaches those computers is not known.

**It only reads.** It asks Ollama four addresses with GET, `/`, `/api/version`, `/api/ps` and `/api/tags`, and LM Studio one, `/api/v1/models`. On port 11434 it asks only the questions for Ollama, and on port 1234 only the one for LM Studio. On a port that you named or added it tries both, one after the other. It loads no model, and it keeps none loaded in Ollama. **For LM Studio that is only a conclusion from its documentation, which speaks of requests to a model and not of this list. It has not been checked with a real one.** It connects only to this computer, first to `127.0.0.1` and, if nobody listens there, to `[::1]`. It uses no proxy, and the command sends nothing to a hub. Ollama writes a line into its log for each question, and LM Studio two entries.

**Port 1234 is also the one on which QEMU waits for `gdb`,** if you start a virtual machine with `-s`. By the source code of QEMU the machine stops as soon as something connects there, and goes on only when somebody continues it in gdb or in QEMU. That was not tried. **If LM Studio does not count as installed, T3TH3R connects to this port only if you name it with `agent servers 1234` or add it with `agent servers add 1234`.** If it does, `agent servers` and `--servers` connect to it once, and a paired agent does it again and again. Then give QEMU another port with `-gdb tcp::PORT`. Or leave out the two commands while such a machine runs, and create [`agent.no-servers`](#send-no-names-of-models) before you pair or update the agent.

**What it cannot do yet:** it shows no speed, no running answers and no servers but these two. The hub gives the model servers of all paired machines [as JSON](#read-the-newest-state). [Its page](#the-page) and [`t3th3r watch`](#watch-live) show them. If a tunnel or a container brings the server of another computer to one of these ports, the agent cannot tell.

The exit code is 0 if the look was complete, also if it found no server. It is 1 if a program did not give all answers or if the list of ports could not be changed, and 2 for wrong arguments.

**It was checked only with invented answers,** in the shape of Ollama 0.24.0, 0.40.26 and the test version 0.41.0-rc1, and of LM Studio 0.4.0 and 0.4.32. What stands here about the behavior of LM Studio comes from its documentation and from reports of others. No test asks a real server. Two tests and the schema check look at the usual ports, but only in CI, on computers without a model server.

### A paired agent asks by itself

**After you [pair the background agent with a hub](#pair-a-machine), it asks the model servers of its computer all the time,** so far Ollama on port 11434, LM Studio on port 1234 if it [is installed](#model-servers-on-this-computer) for the account of the agent, and both on the ports that you added. **An agent that is paired already begins with that by itself as soon as you update it to this build,** also with an installed LM Studio if it has asked only Ollama until now. Update the hub first, because an older one shows LM Studio as `lm_studio`. The agent sends [what they say](#what-an-agent-sends) to the hub, also the names of the loaded models, and every paired browser can read them there. To prevent that, create the file [`agent.no-servers`](#send-no-names-of-models) before you pair or update. It stops the questions to both servers, and there is no switch for only one of them. An agent without a hub, so without the file `agent.token`, asks nothing. If that file is there but broken, it asks and cannot send.

- **It asks each server for its loaded models every 10 seconds,** and every 5 minutes who it is and how many models are on the disk. Ollama writes a line into its log for each question, about 9,500 a day or 0.9 MB. LM Studio gets about 9,200 questions a day, by calculation about 1.2 MB in its log. Whether it ever deletes old log files is not known.
- **It looks at a silent port once a minute,** so it finds a server that starts later within about a minute. An LM Studio that you install later counts within a few seconds, without a new start of the agent, and when both `.lmstudio` and `.lmstudio-home-pointer` are gone, the agent stops asking its port, unless that is on the list. If another program answers on one of these two ports, it gets one small request every 10 minutes, and on a port that you added two. A server that takes its place is found only then. One that gives no answer, or only an error from 500 on, gets one each minute. **If you have or had LM Studio and use QEMU, first read [what that does to it](#model-servers-on-this-computer).**
- **Nobody sees an Ollama on port 1234, an LM Studio on port 11434, or one on port 1234 that is not installed for the account of the agent.** To see it, run `agent servers add 1234`, or `agent servers add 11434`. The agent then finds it within a few seconds.
- **A server that you close leaves the readings after about 10 minutes.** One on the list of ports stays there, marked as not answering, and after 5 minutes the hub makes [an alert](#the-alerts) of it. An LM Studio that begins to ask for a key leaves after less than a minute. If its port is on the list, the port stays there with `no usable answer` and without an alert.
- **Never more than two questions a second** go out, to all ports together. A server that hangs holds up no reading.

**Up to version 0.32.3 Ollama ends if it is asked for its loaded models at the very moment in which one is added to its list or removed from it.** All answers that it is writing are then lost. That is very rare, and each `ollama ps` has the same risk, but a paired agent asks 8,640 times a day. Ollama 0.32.4 and later do not have this fault. So update an older one first, or create `agent.no-servers`.

## Run it in the background

`agent install` sets up the agent on a Mac or a Windows PC, so that it runs all the time. It starts when you sign in. If it ends, the system starts it again, within about 10 seconds on a Mac and within about a minute on Windows.

The background agent takes one sample each second. After you [pair it with a hub](#pair-a-machine), it sends the samples there, and it also [asks the model servers of its computer](#a-paired-agent-asks-by-itself). The hub stores the samples and shows them on [its page](#the-page). Without a hub the agent holds only the newest sample, the sums of the last 10 seconds and the names and counters of [the running programs](#programs) in memory, writes no reading to the disk, asks no model server and sends nothing.

### Install and uninstall

Build the program, then let it install itself for your account.

```sh
cargo build --release --locked
target/release/t3th3r agent install
```

On Windows the second line is `target\release\t3th3r.exe agent install`.

- **Use a normal terminal.** The command refuses `sudo` on a Mac, and a terminal that runs as administrator on Windows.
- On a Mac you must be signed in on the Mac itself, also if you install over SSH. macOS can show a notice about a new background item. If you switch that item off in **System Settings → General → Login Items & Extensions**, the agent does not run.
- The command copies the program, so you can delete the source checkout afterwards. To update, build again and install again. That replaces the running agent. It also helps if [the page](#the-page) or [`t3th3r watch`](#watch-live) says at a machine that its agent needs a restart to show models. **If it is paired and from a build that did not ask model servers, read [what it does from now on](#a-paired-agent-asks-by-itself) before you update.**
- At the end it prints `Installed.` and the path of the log. It does so only after the new agent has run for 5 seconds without a break.
- The system starts the agent with `agent run`. You can also run this in a terminal, but not with `sudo`. If another agent is running, it waits until that one ends.

To remove the agent:

```sh
target/release/t3th3r agent uninstall
```

This stops the agent and deletes the job and the program. **The data folder and the log folder stay.** The command prints their paths. Delete them yourself if you do not need them.

**If the agent was paired, its token stays in `agent.token`, and it is still valid.** Also run `t3th3r hub revoke NAME` on the computer with the hub.

If you no longer have the source checkout, run the installed program from the table below with `agent uninstall`. If Windows does not let it delete itself, the command prints its path, and you can delete the file afterwards.

### Where the files are

| | macOS | Windows |
| --- | --- | --- |
| Program | `~/Library/Application Support/T3TH3R/bin/t3th3r-agent` | `%LOCALAPPDATA%\Programs\T3TH3R\t3th3r-agent.exe` |
| Data | `~/Library/Application Support/T3TH3R/` | `%LOCALAPPDATA%\T3TH3R\` |
| Log | `~/Library/Logs/T3TH3R/agent.log` | `%LOCALAPPDATA%\T3TH3R\logs\agent.log` |
| Job | `~/Library/LaunchAgents/t3th3r.agent.plist` | The task `T3TH3R agent` in Task Scheduler |

| File in the data folder | What it is |
| --- | --- |
| `agent.lock` | An empty file that makes sure that only one agent takes samples. Do not delete it while an agent runs. |
| `agent.node` | Only after pairing: a random ID, by which the hub knows this machine again. If you delete it, the hub takes the machine for a new one after the next pairing. |
| `agent.no-programs` | Only if you create it: the agent then [sends no names of programs](#send-no-names-of-programs). |
| `agent.no-servers` | Only if you create it: the agent then [asks no model servers and sends no names of models](#send-no-names-of-models). |
| `agent.ports` | Only after `agent servers add`: [the ports that you added](#model-servers-on-this-computer), one in each line. |
| `agent.ports.lock` | Only after `agent servers add` or `remove`: an empty file, so that two of these commands do not change the list at once. |
| `agent.token` | Only after pairing: the address of the hub, the address that this machine had when it paired, and the token. **Keep it private.** On a Mac only your account can read it. |

### The log

The log has at most two files of 1 MB each: `agent.log` and the older `agent.old.log`. All times in it are UTC.

- **It holds:** when the agent started, its version, a random ID and its process number, pauses and errors. After the first minute and then every 10 minutes awake, a `timing` line says how regular the samples were, how long the computer slept, and which readings were missing how often and why.
- **After pairing it also holds** lines that begin with `hub`: when the hub took something for the first time and again after a failure (`connected`), why it did not (`failed`, only after 10 seconds, and once for each reason until the hub answers or you pair again), and how many steps of 10 seconds were lost in a long outage (`dropped`) or refused by the hub (`rejected`). These two numbers can be a little too high, because a step can count although the hub has stored it. `waiting` is the number of steps that the hub does not have yet.
- **It does not hold:** readings, names of programs, models, hardware or people, paths, addresses, codes or tokens.
- **It can still show when the computer was in use.** Keep that in mind before you share it.

### Pause

The agent takes no samples while a file with the name `agent.pause` is in the data folder. The process keeps running. On a Mac:

```sh
touch ~/Library/"Application Support"/T3TH3R/agent.pause
rm ~/Library/"Application Support"/T3TH3R/agent.pause
```

In PowerShell on Windows:

```powershell
New-Item "$env:LOCALAPPDATA\T3TH3R\agent.pause"
Remove-Item "$env:LOCALAPPDATA\T3TH3R\agent.pause"
```

The first line of each pair begins the pause, and the second ends it. The log then says `paused` and `resumed`. After a pause of more than 10 seconds the first sample has no rates. `--once` and `--count` ignore this file.

**A paired agent sends one message each second also in a pause,** with its last snapshot from before the pause, but without the names of programs and without the model servers, and with the word that it is paused. It reads nothing new for that and asks no model server. So the hub shows the machine as `paused` and not as offline. The last step before the pause goes out with these messages too, and so do steps that still wait because the hub was away. The machine is `online` again with its first new sample. In a pause before its first sample the agent sends nothing. So if you restart it in a pause, the hub shows the machine as offline until the pause ends.

### Send no names of programs

A paired agent on a Mac with Apple Silicon or on 64-bit Windows sends [the names of up to ten programs](#programs) with its readings. **Every paired browser sees these names, for all machines, and so does [`t3th3r watch`](#watch-live) on the computer with the hub. The name of a program can tell something about you.** The `h` key only hides them on that screen. On Windows the list has the programs of all accounts of the PC, so also those of other people. If a machine should not send any, create an empty file with the name `agent.no-programs` in its data folder. On a Mac:

```sh
touch ~/Library/"Application Support"/T3TH3R/agent.no-programs
rm ~/Library/"Application Support"/T3TH3R/agent.no-programs
```

On Windows the file counts only in the data folder of the account that runs the agent, so other people on the PC cannot stop the names this way. Run these commands in that account, in a normal PowerShell window and not as administrator:

```powershell
New-Item "$env:LOCALAPPDATA\T3TH3R\agent.no-programs"
Remove-Item "$env:LOCALAPPDATA\T3TH3R\agent.no-programs"
```

The first line of each pair stops the names with the next sample. After the second one they are back within about two samples. Neither needs a restart. While the file is there, the agent does not read the list of processes or the name of any program, and the hub gets only the reason `switched_off`. On Windows the GPU usage still comes from counters that have a row for each process that uses a GPU, with its number but without its name. The agent only adds up what these rows say about the GPU. If the agent cannot find out whether the file is there, it sends no names either. `agent uninstall` leaves the file, so it also counts after a new install. `--once` and `--count` ignore it.

**To send no name at all, create the file before you pair the machine.** The data folder is there after [`agent install`](#install-and-uninstall), and an agent that is not paired sends nothing. If the machine is already paired and its agent is from a build that sent no names, create the file before you update it. Otherwise it begins to send them after the update, and browsers that you paired before see them too.

### Send no names of models

A paired agent [asks the model servers on its computer by itself](#a-paired-agent-asks-by-itself), so far only Ollama and LM Studio, and sends [what they say](#what-an-agent-sends) with its readings, also the names of the loaded models. **The name of a model can say what you work on, and it can contain an account name or the address of a private registry.** A port belongs to the whole computer, so this can also be the server of another account, with the models that other people load. With LM Link it can also be a model that runs on a linked computer. **Every paired browser can read these names, for all machines, and so can every program of your account on the computer with the hub.** That is also true for the browsers that you paired before you updated the hub. [The page](#the-page) shows them in every paired browser, and [`t3th3r watch`](#watch-live) on the computer with the hub. In both, `h` hides them only there. The hub never stores them. If a machine should not ask and not send anything about models, create an empty file with the name `agent.no-servers` in its data folder. It counts only in the data folder of the account that runs the agent, so other people on the computer cannot stop the names this way. On a Mac:

```sh
touch ~/Library/"Application Support"/T3TH3R/agent.no-servers
rm ~/Library/"Application Support"/T3TH3R/agent.no-servers
```

On Windows run these commands in that account, in a normal PowerShell window and not as administrator:

```powershell
New-Item "$env:LOCALAPPDATA\T3TH3R\agent.no-servers"
Remove-Item "$env:LOCALAPPDATA\T3TH3R\agent.no-servers"
```

The first line of each pair stops it with the next sample. At most one question that is already on its way still gets its answer. After the second one the list is complete again after about four seconds, or after up to 20 if several other ports hang. Neither needs a restart. While the file is there, the agent opens no connection to a model server, and the hub gets only the reason `switched_off`. If the agent cannot find out whether the file is there, it asks nothing either. `agent uninstall` leaves the file, so it also counts after a new install. `agent servers` and `--once` ignore it.

**To send no name at all, create the file before you pair the machine, or before you update an agent that is already paired.** Otherwise it asks and sends within seconds. The data folder is there after [`agent install`](#install-and-uninstall), and an agent that is not paired asks and sends nothing.

### Limits

- The agent starts when you sign in, not when the computer starts.
- On a Windows PC only one account can have it.
- **Before Windows 11 version 24H2 a console window stays open while the agent runs.** If you close it, the agent ends and starts again within about a minute.
- On a PC with User Account Control switched off, every terminal runs as administrator. You cannot install the agent there.
- There is no background agent for Linux yet, and no pairing.

### Check the installed agent

This script measures how regular the samples are, how many readings are missing, and how much CPU and memory the agent uses. It needs Python 3.12 or later and is part of the source checkout. On Windows, use `py -3.12` instead of `python3`.

```sh
python3 -B scripts/check_background_agent.py
```

**It kills the installed agent** to see whether the system starts it again, and then measures the new one for a minute. It never kills another program.

| Option | What it does |
| --- | --- |
| `--full` | Measures 10 more minutes, and only these count. About 12 minutes in all. |
| `--load` | Keeps every processor core busy during the measurement |
| `--running FILE` | Kills nothing. The first call saves the memory use of the agent in the file, and on Windows also its number of handles. A later call with the same file shows whether they have grown. The agent must have run for an hour before the first call. |

To pass, the median time between two samples must be 980 to 1020 ms, with samples for at least 99% of the seconds. CPU usage and used memory may be missing in at most 1% of the samples. The agent must use less than 1% of one core and less than 50 MB of memory. Between two calls with `--running` its memory may grow by at most 5 MB and its handles by at most 50. If a paired agent could not reach its hub for hours in between, the memory can have grown by more.

The exit code is 0 for a pass, 1 for a value outside its limit, and 2 if the script could not measure. If you pause the agent, the script stops at once, also its load. A call with `--running` needs a `timing` line from the last 11 minutes. If there is none, the agent was paused, the computer slept, or the agent no longer takes samples.

## The hub

The hub is the same program in another role. It runs on one computer and keeps the history of all your machines in one database. [Its page](#the-page) shows the newest readings of all machines, their last 5 minutes and their sums in a paired browser. The browser can also read [their last 7 days](#read-the-history) and [the tokens of each day](#read-the-tokens-of-each-day), but only as JSON. The interface between the agent and the hub is version 1 and can still change, so use the same build on all machines.

| Command | What it does |
| --- | --- |
| `t3th3r hub run` | Runs the hub in this terminal, on macOS and Windows. If another hub is running, it waits until that one ends. |
| `t3th3r hub install` | Runs it in the background, only on a Mac. It works like [the install of the agent](#install-and-uninstall), and both can be installed together. |
| `t3th3r hub pair` | Prints a code for one machine. The code works once, within 10 minutes. After five wrong codes it stops working. |
| `t3th3r hub pair --may-sleep` | The same for a machine that you often turn off or let sleep. It makes [no alert](#the-alerts) when it is silent. |
| `t3th3r agent pair URL CODE` | Runs on the machine that you want to add. See [Pair a machine](#pair-a-machine). |
| `t3th3r hub pair --viewer [NAME]` | Prints a code of the same kind for one browser, and a link with it. See [Pair a browser](#pair-a-browser). |
| `t3th3r hub revoke NAME` | The hub takes nothing more from the machine, or the browser can no longer read. The history of a machine stays. Put a name with spaces in quotation marks. |
| `t3th3r hub price 0.20 [--from 2026-01-01]` | Sets your price of electricity in dollars, from this date on or from today on. See [What it costs](#what-it-costs). |
| `t3th3r hub price` | Prints all prices and says which one counts today |
| `t3th3r hub usage forget claude-code [NAME]` | Deletes [the days of Claude Code](#read-the-tokens-of-each-day) from one machine, or from all without a name. |
| `t3th3r hub usage forget codex` | Deletes the days of Codex |
| `t3th3r status --line` | Prints the state of all machines in one line, on the computer with the hub. See [In the terminal](#in-the-terminal), also for its options. |
| `t3th3r watch [--scheme NAME]` | Shows all machines live in the terminal, only on a Mac so far and on the computer with the hub. `q` ends it. See [Watch live](#watch-live). |
| `t3th3r hub uninstall` | Stops the hub and deletes its job and its program |

`hub pair`, `hub revoke`, `hub price` and `hub usage forget` also work while the hub is running.

To see that the hub runs, open `http://127.0.0.1:7433` on the same computer. If this browser is not paired, the page says so. [After you pair it](#pair-a-browser), it shows [your machines](#the-page).

### Pair a machine

Both computers need this program. If they are not the same computer, both also need Tailscale, signed in to the same network. Use normal terminals, without `sudo`. In all commands here `t3th3r` stands for the program that you built, for example `target/release/t3th3r`.

**A paired agent on Apple Silicon or on 64-bit Windows also sends the names of programs,** and every paired browser sees them. **Every paired agent also asks the Ollama of its computer and an installed LM Studio all the time and sends the names of the loaded models.** Every paired browser sees these too. If a machine should never send one, stop [the programs](#send-no-names-of-programs) or [the models](#send-no-names-of-models) before step 3. If its Ollama is older than version 0.32.4, first read [what can happen to it](#a-paired-agent-asks-by-itself), and if it has or had LM Studio and you debug virtual machines with QEMU there, [about port 1234](#model-servers-on-this-computer).

1. On the computer that keeps the history, start the hub with `t3th3r hub install` on a Mac or with `t3th3r hub run` on Windows.
2. On the same computer, run `t3th3r hub pair`. It prints a code and the complete command for the next step:

   ```
   Code: WDJB-MJHT (for one machine, valid for 10 minutes)
   On this machine:     t3th3r agent pair http://127.0.0.1:7433 WDJB-MJHT
   On another machine:  t3th3r agent pair http://100.64.0.1:7433 WDJB-MJHT
   ```

3. On the machine that you want to add, run the line that fits. The computer with the hub can also be a machine in it. If everything went well, the answer is `Paired. The hub calls this machine "NAME".`
4. If the answer also says `Now run: t3th3r agent install`, [install the agent](#install-and-uninstall). An agent that runs already begins to send within a second. If it is from an older build, install it again.

- **The name** is the one in the settings of the computer, cut to 64 characters. If another machine already has it, the new one becomes `NAME (2)`.
- **Pair again** if the machine got another Tailscale address. The log of the agent then says `address_changed`. The hub keeps the history of the machine, and the old token stops working. The machine gets the name that its computer has now.
- **`--may-sleep` belongs to the code.** To change it later, pair the machine again, with or without this word. The last pairing counts, and nothing else changes.
- **To change to another hub,** pair the machine with the new one. Steps that still wait go there too. The old hub keeps the history and still accepts the old token, so also run `t3th3r hub revoke NAME` there.
- **If the command fails after it has sent the code,** make a new code. It never sends one twice.
- **A copied disk has the same `agent.node`.** Then the hub takes both computers for one machine, and pairing the copy locks out the original. Delete `agent.node` on the copy before you pair it.

### Pair a browser

A paired browser can read the names, the hardware, the newest readings and the last 7 days of all your machines, [the names of the programs](#programs) that use the most there and [of the models](#model-servers-on-this-computer) that are loaded there, your [price of electricity](#what-it-costs), and [the tokens of each day](#read-the-tokens-of-each-day). Such names can tell something about you, so a machine can also send none [of its programs](#send-no-names-of-programs) or [of its models](#send-no-names-of-models). A paired browser cannot change anything.

1. On the computer with the hub, run `t3th3r hub pair --viewer`. You can add a name, for example `t3th3r hub pair --viewer "My phone"`. The command prints a link for each address of the hub:

   ```
   Code: WDJB-MJHT (for one browser, valid for 10 minutes)
   On this computer:   http://127.0.0.1:7433/#WDJBMJHT
   On another device:  http://100.64.0.1:7433/#WDJBMJHT
   A browser counts for one of the two addresses only. Use the one that you want to keep.
   ```

2. Open the link that fits in the browser that you want to pair. Another device needs Tailscale, signed in to the same network. Then click `Pair this browser`. If everything went well, [your machines](#the-page) appear.

   Without the link, for example on a phone, open only the address, `http://100.64.0.1:7433` here, and type the code on the page. Small letters are fine too, also without the dash. The page sends it only when all 8 letters are there and you click.

- **The name** is the one that you gave, or `Browser`. If a machine or another browser already has it, the new one becomes `NAME (2)`. If you pair the same browser again at the same address, the new entry replaces the old one.
- **The browser keeps a cookie for 400 days.** Each new [stream](#read-the-newest-state) starts the 400 days again. The cookie works only at the address of the link and only from the address that the device had when it paired. If one of them changes, or if you delete the cookies of the browser, pair it again.
- **To take it away,** run `t3th3r hub revoke NAME`. If you do not know the name, use any other word. The command then lists all machines and browsers. **One browser can have more than one entry:** one for each address at which you paired it, and an old one from before you deleted its cookies. Then revoke them all. A stream that is open ends within 10 seconds.
- **If the page stays empty, reports error 431, or says `Hub unreachable` although the hub runs,** other programs on the computer with the hub can have set too many cookies. Delete the cookies of this address in the browser and pair it again.
- **Open the page only while Tailscale is on.** [Nobody can check who answers](#what-can-reach-it) at that address.

#### The page

[The picture above](#t3th3r) shows the page in a wide window. It gets new readings each second. At the top are the sums of all machines:

- **Of the machines that are online:** cores, GPUs, memory, watts, and what these watts cost in an hour.
- **Of all machines:** the energy since midnight and its cost. The head of the page has the same amount again. If you have set no price, there is no amount, only a dash.
- **What is missing in a sum stands below it,** for example `1 of 2 machines`, `PCs: CPU and GPU only` or `partly measured`. On a phone some of it stands only in the note.

**Every cost is an estimate, and the real one is higher.** See [what is in it and what is not](#what-it-costs). The cost of a month is what the watts of now would cost in 30 days, and no forecast.

Click or tap a sum to open its note. It lists what each machine adds to it, also the machines that add nothing. Without a price, the one of the cost has only the command that sets it. The one of the alerts says what is wrong since when, and each alert leads to its machine. Two more notes are behind `Fleet Monitor` and `Live`. The first one has [the color themes](#color-themes) and the other views, which are not there yet. The second one is about the connection to the hub.

Below is one card for each machine, with its newest readings:

- **The machine:** a picture of its kind, its name, its processor, cores and memory, and whether it is online.
- **Six fields:** CPU, GPU, heat, RAM, VRAM on a PC or swap on a Mac, and watts with their cost. A very narrow card leaves out that cost. Below them are the speed of the fan and the uptime. A machine with more than one graphics card has a line for the others.
- **A graph of the last 5 minutes:** CPU and GPU from 0 to 100%. With more than one graphics card, it is the one of the field above. Press `c`, or click or tap `Chart` at the bottom, and all cards show their watts instead. The label then says how high the upper line is, for example `Power, 0–300 W`. The browser remembers your choice.
- **A gap in a line** means that there was no reading for more than 5 seconds. Nobody knows what was in between, so nothing joins the two sides. If the agent sends these readings late, the page puts them in about 15 seconds after the gap, as averages of 10 seconds. If the source of a reading changes, a new line begins without a connection to the old one.
- **Three numbers about its model servers.** "Models loaded" is how many are in the memory now, and below it is how many are on the disk. "Active streams" and "Decode" are dashes: T3TH3R does not ask for streams yet, and Ollama and LM Studio report no live speed. The small word below says how it is now: `no model` is loaded, a server gives `no answer`, or it is `not reported`. A plus means "at least", for example `1+` if one of two servers does not answer.
- **The loaded models and their servers.** A card has room for five names. If there are more, it shows four and how many are missing. Click or tap the names or a server to see all models with their memory, as far as the server says it, and all servers, also what is wrong with one. If a port that you added gives no answer, the note has the command that takes it [off the list](#model-servers-on-this-computer). A server that you closed disappears after about 10 minutes if its port is not on the list. The details of the machine have the whole names, how much text each model can take, and the version and port of each server. A pale name is from the last answer of a server that does not say now what is loaded, for example because it is silent or busy. That counts for each name, so the one beside it can be new.
- **If a card has no server,** it says why. So far T3TH3R finds only [Ollama and LM Studio](#model-servers-on-this-computer). If only another server runs, or an LM Studio without its server or of another account, the card says `No model server found here.` `Switched off on this machine.` is only about model servers: the file [`agent.no-servers`](#send-no-names-of-models) is there.
- **An agent from an older build sends no models,** and its card says that it needs an update. [Install the new build](#install-and-uninstall) on that machine, but first read [what the agent does from then on](#a-paired-agent-asks-by-itself).
- **A dash** means that there is no reading, and never 0. A short text says why, for example `not measured`. "est." is an estimate.
- **The color of an alert** marks a reading at its limit, or something else that you should look at. In the first theme it is orange. A machine with [an alert](#the-alerts) has a frame in this color.

**You can check every number.** Click or tap a value on a card, or let the mouse wait on it. Its note says:

- how old the reading is, where it comes from, and whether it is measured or an estimate
- what the number contains and what it does not. For the watts it lists the parts.
- for a dash, why there is nothing and whether it comes by itself
- for a high value, why it is high

**Choose how many columns the cards have** with the signs at the right end of the head, or with `1`, `2` and `3`. There are never more columns than machines, and at most two for four machines. Three need a window that is at least 1216 pixels wide, and two need 814. In a narrower one, for example on a phone, there is one column and no choice. The browser remembers your choice for all its pages.

**Press `?`, or click or tap it at the bottom, to see what the keys, signs, colors and words of the page mean.** The keys at the bottom are buttons too.

Click or tap the head of a card, or press Tab, in Safari Option+Tab, until it has a frame and then Enter, to see the details of the machine: its hardware, every GPU, its model servers, the parts of its watts and the last gap. In a wide window they stand beside [the programs](#the-programs-on-the-page), and `Back to the programs` leads back. In a narrow one and on a touch screen they open above the page. The button below them, for example `All 22 readings with source and age`, opens the list of all readings of the machine and its GPUs. A source or a reason that the page does not know is there with its raw name.

If the hub is silent for 5 seconds, the readings turn pale and the page connects again by itself. After a minute it says `Hub unreachable` and shows dashes, because nobody knows the state of the machines then. The graphs stay, but they are pale and say since when there is no data. The page now tries again every 10 seconds, and at once if you click `Try now`. A page that you cannot see ends its connection and goes on when you come back.

**After an update of the hub, an open page loads itself again,** at the place where you were. If you have opened a note, it waits until you close it.

One browser can show the page four times. One more ends the oldest one. That one says `Open elsewhere` and goes on after a click on `Go on here`.

#### Color themes

**Press `t`, or click or tap `Theme` at the bottom, to choose one of twelve color themes.** Three have colors of our own: T3TH3R, with which the page begins, Soft and Lime. The others have the colors of Dark Modern, Dracula, Night Owl, One Dark, Tokyo Night, Gruvbox Dark, Catppuccin Mocha, Light Modern and Flexoki Light. The list is also behind `Fleet Monitor`.

![The same card of an invented machine in all twelve themes](docs/images/themes.png)

- **The page changes at once** when you choose one. `t` goes to the next one, and the arrows go through the list.
- **Enter or the cross keeps it.** Esc or `Back to`, with the name of the old one, brings the old one back.
- **Only this browser changes,** in all its pages that are open, and it remembers your choice. A phone and a computer can have different ones.
- **If your system has its own high-contrast colors,** the page uses those, and there is no list.

The view in the terminal has [the same twelve](#color-themes-in-the-terminal), with a choice of its own. [Whose colors these are](docs/themes.md) stands on a separate page, with their license.

#### The programs on the page

Below the cards is a table of [the programs](#programs) that use the most CPU or memory, **at most ten for each machine and not all that run.** From four machines with a list on, it begins with 12 rows and a button for the others.

- **Sort it** with a click or tap on `Program`, `CPU` or `Memory`, or with `s`. The browser remembers your choice.
- **See one machine** with its tab, or go through all of them with `m`. The tabs are there if at least two machines have a list. A line below the table says why a machine has none.
- **The numbers are new at once, but the rows change places at most every 5 seconds.** They stay where they are while you use the table with the mouse or the keyboard, and 2 seconds longer. If the mouse only lies there, they go on after 30 seconds.
- **Click or tap a program to see its details:** its part of what the whole machine uses, and the watts of that machine. They begin with the first program of the table and stay with it while it is in the list, until you choose another program or another tab. The watts of a single program are not known. If the program leaves the list, it can still run.
- **Some names are easier to read here.** `svchost` is `Windows services`, for example. Let the mouse wait on the name, or open the details, to see the real one. A program whose name is only a version is `unnamed (1.2.3)`.

**To hide the names, press `h`, or click or tap `Hide names` at the bottom, in a narrow window and on a phone `Hide`,** for example before you show the page to somebody. Then the page says `hidden` instead of each name of a program or a model, also in the details, until you press `h` again. **This changes only what this browser shows,** in all its pages that are open. The browser remembers it, but it still gets the names, and so does every other paired browser. To stop that, let the machine send no names [of programs](#send-no-names-of-programs) or [of models](#send-no-names-of-models).

#### What the page does not have yet

**This is the first part of the dashboard.** Graphs of hours and days are still missing, and so are the other views behind `Fleet Monitor`. "Active streams" and "Decode" are still dashes: T3TH3R does not ask for streams yet, and Ollama and LM Studio report no live speed.

#### Read the newest state

| Address in a paired browser | Answer |
| --- | --- |
| `http://127.0.0.1:7433/t3th3r/v1/devices` | All machines with their state, their newest readings, [the programs that use the most](#programs), [the model servers](#model-servers-on-this-computer) and [what they used today](#the-energy-of-today), the sums, and [the price of electricity](#what-it-costs) |
| `http://127.0.0.1:7433/t3th3r/v1/devices/ID` | One machine, by the `id` in the first answer |
| `http://127.0.0.1:7433/t3th3r/v1/stream` | The first answer again each second, as a stream of server-sent events |

The first two give JSON. **A page that reads the stream needs about 2.7 MB an hour with three machines,** and it would be 61 MB without compression. That matters on a phone without Wi-Fi. Both numbers are from a measurement with the 3,600 events of three invented machines. Each had ten programs and ten loaded models, and the readings changed all the time. Without model servers it was 2.4 MB. By calculation the network and Tailscale add about 1 MB an hour. With ten such machines the stream needs about 19 MB an hour, because gzip finds repeated text only in the last 32 KB. [The page of the hub](#the-page) uses the stream as long as you can see the page. The hub compresses the stream and the files of the page with gzip for everybody who asks for it with `Accept-Encoding: gzip`, as every browser does.

Each machine has a `state`:

- **`online`:** its newest sample is less than 5 seconds old.
- **`stale`:** less than a minute, or the hub [could not hear the machine](#the-alerts) until less than a minute ago.
- **`offline`:** it has been silent for a minute, and the hub had enough time to [hear it](#the-alerts).
- **`paused`:** somebody has [paused its agent](#pause).

A machine that is offline or paused has only its hardware, the time of its last sample and its energy of today in the answer. The field `programs` has [the programs that use the most](#programs) and the age of that list. It is `null` for such a machine and for one whose agent lists none, such as an Intel Mac.

The field `servers` has [the model servers](#model-servers-on-this-computer) of the machine, the names of their loaded models, and in `sum` what they do together. It is `null` for a machine that is offline or paused, until its first message after a start of the hub, and if its agent is from an older build. `totals.servers` has the same sum for all machines that are online, and how many of them have a list.

- **If a server stops saying which models are loaded, its last answer stays for a minute.** Then its `models` are `null`, because nobody knows what is loaded now. An empty list means that none is. But if a machine has 32 models here, [more can be loaded](#model-servers-in-a-snapshot), also on a server with an empty list. The sum of such a machine then has `at_least`.
- **`"at_least": true` stands beside a sum** if a server does not say its part of it, or if a machine has 32 models here. A sum of which nobody knows anything is `null`, and never 0.
- **No agent says yet whether an answer is running.** So `streams` is always `null` and `work` always `unknown`. For the same reason each server with a loaded model is marked with `is_silent`, and `silent` in a sum counts these servers. **That does not mean that they are down.**

Other programs use the same paths without `/t3th3r`, with a token in an `Authorization: Bearer` header. On the computer with the hub they can take the one in [`hub.viewer`](#what-can-reach-it), but not for the stream. For other computers the hub gives no tokens yet. [docs/openapi.json](docs/openapi.json) describes the answers. **They can change in any way until M5,** the step that makes this interface stable.

#### The alerts

`alerts` in the same answers says what somebody should look at now. Each one has a `kind`, the `id` of the machine as `device`, and the time when it began as `since_ms`. One of the kind `server_down` also has `ports`. The hub sends no message to a phone yet.

| `kind` | From | Until | For |
| --- | --- | --- | --- |
| `stale` | The newest sample is 5 seconds old | A new sample or a pause, or it becomes `offline` | Desktops |
| `offline` | It is a minute old | A new sample or a pause | Desktops |
| `heat` | A sample with the thermal state 2 or 3 | A minute of samples below 2 | Macs, also laptops |
| `memory_pressure` | A sample with level 2 | A minute of samples below 2 | Macs, also laptops |
| `server_down` | A model server on a port that [you have added](#model-servers-on-this-computer) has not answered for 5 minutes | It answers, also with an error, or a pause, or the machine [sends no model servers](#send-no-names-of-models) any more. Also a minute without a word about the port, for example after you have taken it off the list | All machines |

- **A silent laptop is no alert,** and neither is a desktop that you paired with `--may-sleep`, or a machine of which nobody knows whether it is a desktop.
- **A pause is no alert.** If a desktop becomes silent in a pause, it is one after a minute.
- **`heat` and `memory_pressure` also end** with a pause, and when the hub has got no value for a minute. A single failed reading changes nothing.
- **A model server that you have not added makes no alert,** because closing one is normal. A machine has one such alert, also if several of its servers are down, and `ports` names them, and so does the note of the alert. To end it, start the server or run `t3th3r agent servers remove PORT` on that machine. After both the alert can stay for about a minute, or for two if other servers there hang.
- **A model server that loads a model is not down.** But if it does not say for 5 minutes which models are loaded, its state is `no_answer`, and 5 minutes later it is an alert.
- **The 5 minutes begin again** after a pause, after a start of the hub, and after a minute in which it heard nothing about the port, for example because the machine slept, had no network or started again.
- **`since_ms` is `null` if nobody knows the beginning.** That is so if the first value after a start of the hub, after a pause or after a minute without a value is already too high. For a desktop that was off already when the hub started, it is so if the hub does not know the time of its last sample. For `server_down` the beginning is the time when the server last said which models are loaded. If nobody knows that, it is the first message without an answer, and `null` if the hub knew nothing about the port before that message.
- **The hub does not blame a machine for its own breaks.** A machine that is silent gets a whole minute before it is an alert after the start of the hub, after more than about 2 seconds in which the hub hung, could not read its database or slept with its computer, and after a step that the hub could not store. The same is true after you have paired the machine. If a break was shorter than about 15 seconds, a machine that was silent before it gets no new minute.
- **A lost network of the hub computer is no such break.** While that computer has no network, or while Tailscale is off on it, the other desktops become alerts, because the hub knows only that they are silent.
- **A desktop that starts twice within a minute** can be a `stale` alert for up to 10 minutes although it sends, because its messages look late.
- **An agent from an older build says nothing in a pause.** On a desktop that is an alert, so install the same build on all machines.

#### The energy of today

`energy_today` in the same answers is what a machine has used since midnight, in watt-hours. The one under `totals` is the sum of all machines, **also of those that are offline now.** The other sums are only of those that are online. The hub adds it up again once a minute, and midnight is the one of the computer with the hub.

**The real use is higher, because only what somebody measured is in the number:**

- **Time:** nothing is added while a machine sleeps, while its agent is paused or stopped, and for each hole of more than 5 seconds. `covered_ms` says how much time of the day is in it. If the processor and the graphics cards have different times, it is the shortest one. **A processor or card without any reading since midnight is missing in the number, and `covered_ms` does not show it.** Look at `scope`: it says `processor_and_gpus`, or only `processor` or `gpus` if the other one is missing. If one of several cards is missing, nothing shows it.
- **Parts:** a PC has only its processor and its NVIDIA cards in it. A Mac is [measured behind its power supply](#apple-silicon-whole-mac-power).
- **Late steps:** if the hub or the network was away, the agent sends the missing steps later, and the next sum has them.

It is `null`, and never 0, if nobody measured the power of a machine today or if a sum failed. It is also `null` for about a minute after midnight, and for about a minute after the agent of a new machine has started, until a sum finds the first steps.

**In two cases it can be too high,** because some time from before midnight counts for the new day:

- **Requests were late at midnight.** Then it is up to a minute, or more if the hub computer slept.
- **The clock of the hub computer was fast before midnight,** and somebody has corrected it since. Then it is up to as much as the clock was wrong.

#### What it costs

The hub knows your price of electricity only if you type it. Run this on the computer with the hub, with the price of a kilowatt-hour in US dollars:

```
$ t3th3r hub price 0.25 --from 2027-01-01
From 2026-01-01: 20 cents per kWh (counts today)
From 2027-01-01: 25 cents per kWh
The hub uses it within a minute. Every paired browser can read it.
```

- **A price counts from its date until the next one,** always for whole days of the computer with the hub. Without `--from` it counts from today on. The date can be in the future, for example if you know when your tariff changes.
- **To correct a price,** type the right one for the same date. You cannot take a price away.
- **There is one price for all machines and all hours of the day.** For a laptop that you charge somewhere else it is wrong.
- **Your shell can keep the command in its history,** and the price with it. On a Mac, other accounts can also see it in the list of processes while the command runs.

`price` in the first and the third answer is the one of today, in US cents: `{"cents_per_kwh": 20.0, "from": "2026-01-01"}`. It is `null` if no price counts today, and until the first sum of the energy after a start of the hub. **If `price` is still missing after a minute, install the hub again.** The installed hub is a copy of the program, and an older one ignores the price without a word. On Windows, stop the hub instead and start the new program with `t3th3r hub run`.

The hub sends no cost. [The page](#the-page) computes it. In cents it is the value of `power` or `energy_today` times `cents_per_kwh`, divided by 1,000. At 20 cents, 100 W cost 2 cents an hour, and 500 Wh cost 10 cents.

**The real cost is higher.** These parts are missing in the number:

- **On a PC:** everything except the processor and the NVIDIA cards, so the mainboard, the memory, the disks, the fans, a card of another maker and the loss in the power supply. The processor is missing too if Windows does not offer [its counters](#processor-power-on-windows). Nobody has measured yet how much all that is.
- **On a Mac:** the loss in its power supply. Without a reading for [the whole Mac](#apple-silicon-whole-mac-power) only the chip is in it.
- **Everything else on your bill:** monitors, the router and other devices, fixed monthly fees, and taxes that are not in the price that you typed.
- **Time without a measurement:** while a machine sleeps, while its agent is paused or stopped, and each hole.

#### Read the history

The same browser can read the past of one machine at `http://127.0.0.1:7433/t3th3r/v1/history`. The question comes after a `?`. This one asks for 24 hours of the CPU usage and the watts:

```
?device=ID&metric=cpu_usage&metric=power&range=24h
```

- **`device`** is the `id` of the machine in the answer of `devices`.
- **`metric`** is a name from [Read a snapshot](#read-a-snapshot) that changes with time, but not `uptime`, or `power` for what the machine draws. One question can have up to 8, and the answer has every GPU.
- **`range`** goes from `1m` to `7d`, in whole minutes (`m`), hours (`h`) or days (`d`).

| Range | One point stands for |
| --- | --- |
| Up to 5 minutes | One sample. Where the hub missed some, the stored 10 seconds that have them |
| Up to 33 hours | 10, 20, 30, 60 or 120 seconds, the shortest that gives at most 1,000 points |
| Up to 7 days | 5, 10 or 15 minutes, by the same rule |

- **A line has a hole where nobody measured,** and another source or status begins another line. Never connect two pieces in a chart.
- **`breaks` says why:** the computer started again (`restarted`), only the agent did (`stopped`), somebody paused it (`paused`), the computer slept (`asleep`), it was awake but was not measured (`missing`), or nothing newer has arrived yet (`no_data`, also in a pause that still lasts). A short break inside of a long step is not in the list and does not cut a line. A break that began more than 8 days ago is not in the list once the machine is back, so the chart only begins later.
- **`power` is never a mix.** It has one `scope` for the whole answer, and only points at which every part of it had a value. If a graphics card came later, the line begins with the card. If a card with another PCI address took the place of one, there is no line until the old card is out of the range.
- **After a time without the hub or the network** the agent sends the missing steps, and the next answer has them.

#### Read the tokens of each day

The hub can store how many tokens Claude Code has used on each day on each machine, and how many Codex has used in a whole account. **Nothing sends these days by itself yet, and [the page](#the-page) does not show them.** So the lists stay empty for now. A later view will show them as a year with one square for each day.

The same browser reads them at `http://127.0.0.1:7433/t3th3r/v1/usage/days`. The answer has the last 53 weeks until yesterday. Each week begins on a Sunday.

- **`days`** has each day with its `tokens`: all of them, and those of `claude_code` and `codex` alone. For Claude Code it also says how many were new input (`in`), read again from the cache (`cached`), newly written to it (`cache_new`) and written by the model (`out`).
- **A day without a number is never a 0.** It is not in the list, or the source is not in its day.
- **`missing`** says who has no number for a day: a source, or one of its machines by its place in `machines`. Then it is **at least** `tokens`. `is_exact` says whether nobody is missing in the whole time.
- **`level`** is the step of the color, from 0 for no tokens to 4. The days with tokens are in four quarters, and equal days have the same step. So one huge day does not make all others pale.
- **`sources`** says for each source whether it `counts`, since when, and on which machines. A machine on which Claude Code was switched on is missing on each day without a number. The hub stops waiting for it when somebody switches it off there or revokes the machine, or after 30 days in which the machine has sent nothing at all. Then it is no longer missing on the days after its last word. The days that it has sent stay.

**These numbers can show when you worked, and every paired browser can read them.** The answer has no names of models, but the database has those that Claude Code used. The hub deletes each day after 400 days. To delete all days of a machine before that, also of one that you have revoked, run `t3th3r hub usage forget claude-code NAME`. A machine on which Claude Code is still switched on is then missing on these days until it sends them again. A copy of the database that you have made still has them. If Codex suddenly answers with less than half of all tokens, it is probably another account. Then its `state` is `other_account`, and the hub keeps the days that it has and takes no new ones until you run `t3th3r hub usage forget codex`.

**If somebody else had the token of a machine,** the days from it can be false, and `t3th3r hub revoke` does not delete them. A day of Claude Code never changes, so the true one could not take its place. So after that also run `t3th3r hub usage forget claude-code NAME`, and `forget codex` if this machine has asked Codex. Days of Claude Code from more than 30 days ago do not come back.

### In the terminal

On the computer with the hub, also over SSH, `t3th3r status --line` prints the state of all machines in one line, and [`t3th3r watch`](#watch-live) shows them live. Both need no code and change nothing on the hub.

```
● 3 of 3  3 models │ Studio GPU 72% CPU 41% │ Desk GPU 96% CPU 34% │ Laptop GPU  9% CPU 17% │ 358 W est.
```

| Option | What it does |
| --- | --- |
| `--line 2` | Prints two lines: the sums, then the machines. Only an error is one line. |
| `--machine NAME` | Shows only this machine. If another one has an alert, `▲ 1 alert` stands before it. With `--line 2` only the second line is about it. |
| `--width N` | The room for the line, at least 12. Without it the line takes `COLUMNS` minus 4 if that is set for programs. Otherwise it takes the whole width of the terminal on a Mac, and 100 in a pipe and on Windows. |
| `--tmux` | Writes the colors for tmux. |

- **The line takes the longest text that fits,** also while the watts and the cost change. With more room it has small bars, RAM and cost. With less these leave first, then the number of loaded models, then the machines, then the sums. If there is no room for the machines, the number stands in their place. An alert, or a machine that is away, always stays: `▲ Studio RAM 93%`, `○ Laptop offline`.
- **First comes what matters most:** an alert, such as `▲ Studio is hot, 1 more`. Without one it is who is away or how many machines are online.
- **`3 models` are those that Ollama and LM Studio have loaded now** on all machines that are online. T3TH3R knows no other model servers yet. `3+` means at least so many, because not each machine or server says it. If nobody can say it, there is an empty place. With an alert, or if no machine has a model server, the line leaves it out.
- **The numbers and words are those of [the page](#the-page).** What nobody knows is left out. The RAM of a Mac is always an estimate, also without `est.` in the line.
- **Without an answer the line says why:** `Hub not running`, `Hub does not answer`, `No hub on this computer` or `Install the hub again`. It waits less than a second for an answer.
- **`Install the hub again` means** that the hub is from another build, or that the file with [its token](#what-can-reach-it) is missing or old. On Windows, stop the hub and start the new program with `t3th3r hub run`. If the text stays, look into [the log of the hub](#files-of-the-hub).
- **For a script:** the line has the sign `●` only if all machines are online and none has an alert. So `t3th3r status --line | grep -q '●'` says whether all is well. This does not hold with `--machine`. The line always has codes for colors, also in a pipe. With [`NO_COLOR`](https://no-color.org) it has only bold and reversed letters. The exit code is 0 for each of these lines, 1 if it could not print one, and 2 for wrong words.

After `hub install` you can add this line to `~/.zshrc`. Then `t3th3r` is enough in each new terminal:

```sh
alias t3th3r="\"$HOME/Library/Application Support/T3TH3R/bin/t3th3r-hub\""
```

A second line gives a short word for the state of all machines. That helps on a phone, where you then only type `fleet`:

```sh
alias fleet='t3th3r status --line'
```

**The name `t3th3r` is the installed program, so it cannot install a newer one.** For that, still use the one that you built: `target/release/t3th3r hub install`. A script does not know the short names. It needs the full path.

### Watch live

`t3th3r watch` fills the terminal with all machines, and new numbers come once a second. The short name `t3th3r` comes from the line for `~/.zshrc` in [In the terminal](#in-the-terminal). The view runs on the computer with the hub, so far only on a Mac. Over SSH you see the same, also on a phone.

- **At the top** are the state of the hub, the first alert, what today has cost and, from 18 rows on, the sums of all machines.
- **Each machine has** bars for CPU, GPU, RAM and VRAM. A Mac has its swap in place of the VRAM, and a PC without a graphics card its page file. With enough room, heat, power, cost, fan and the time since its start stand beside them.
- **The models of each machine** stand in a line below its bars or in the lower edge of its frame: the names of those that are loaded, or how many are on the disk. So far T3TH3R finds only [Ollama and LM Studio](#model-servers-on-this-computer). If only another server runs, or an LM Studio without its server or of another account, the machine says `no model server found here`. `tok/s` has a dash, because Ollama and LM Studio report no live speed. Look at one machine with `m`: if there is room, up to three models have a line each, with the most text that they can take, such as `up to 32.8K`. More are only counted, and `t3th3r agent servers` on that machine lists all.
- **A server that does not answer,** or only with an error, stands there in the color of the numbers, such as `port 8080 no answer`. Start it, or take its port [off the list](#model-servers-on-this-computer). A server that you closed disappears after about 10 minutes if its port is not on the list. The name of a model is pale while its server does not say what is loaded, for example because it loads another one. `switched off on this machine` is only about model servers: the file [`agent.no-servers`](#send-no-names-of-models) is there.
- **An agent from an older build sends no models.** Its machine says `this agent needs an update to show models`, and everything else works as before. [Install the new build](#install-and-uninstall) on it, but first read [what the agent does from then on](#a-paired-agent-asks-by-itself). Until all agents are new, the number of loaded models has a `+` or is left out. `this hub needs an update to show models` means that the hub is older than `watch`: [install it again](#the-hub).
- **Graphs show the last 5 minutes** of the CPU and the GPU, where there is room for them, and of the power too if you look at one machine. They are complete from the start, because the hub has kept the readings. Without a reading for over 5 seconds a graph has a gap. The line below a graph says if nothing new has come since a certain time. If there is room, it also names a gap that is too short to see.
- **Below them are the programs** that use the most, as [on the page](#the-programs-on-the-page): the largest of each machine, not all, and from a Mac only those of one account. From 117 columns on, and if the list has at least 10 lines, the details of one stand beside it, such as its part of all that is in use and the watts of its machine. With fewer lines the list gets shorter, and then it goes away. Its order changes at most every 5 seconds, and not for 5 seconds after an arrow key.
- **The names of programs and models are visible in it,** also to somebody who sees your screen. `h` hides them in the whole view until you press it again or end the view. The next start shows them. The line of `status` never has one.
- **The numbers and words are those of [the page](#the-page).** The color of an alert means that there is something to look at, orange in the first theme.
- **Pale numbers are old.** If the hub is silent for 5 seconds, all of them turn pale, and only an alert keeps its color. After a minute they are gone, and the view says what to do. When the hub is back, it goes on by itself.

| Key | What it does |
| --- | --- |
| `q` | Ends it, like Ctrl+C |
| `s` | Sorts the programs by CPU, by memory or by name. By name only while the names are visible. |
| `m` | Shows one machine with all that there is room for, such as three large graphs, the parts of its watts and only its programs. Then the next one, and after the last one all again. |
| `h` | Hides the names of the programs and models, or shows them again |
| `t` | Opens the list of [the color themes](#color-themes-in-the-terminal) |
| `?` | Explains the signs, colors and words. `?` or Esc closes it. |
| `↑` `↓` | Choose a program if its details stand beside the list. Otherwise they scroll the programs, a long list of machines, or the explanation. |

The last row has only the keys that do something at the moment.

**It fits into each window from 38 columns and 12 rows on.** With less room the machines get smaller, down to one line for each. If even that is too much, those with an alert stay and the arrows scroll the others. 80 columns and 24 rows show three machines with all their bars. On a phone, 45 columns are enough for that. The three have their graphs too from 110 columns or from 30 rows on, and on a phone from 41 rows on. In a small window the models leave before the bars, and `last 5 minutes` before the models. Then `m` still shows both for one machine, except in a very small window.

**Only on the page** are where a number comes from and how old it is, the value at one moment of a graph, the memory of each model, and all the other readings, such as the heat of a second GPU.

It takes the 16 million colors only from a terminal that sets `COLORTERM`. SSH does not send that, so there it has 256. [In tmux](#color-themes-in-the-terminal) that is different. With [`NO_COLOR`](https://no-color.org) it has only bold and reversed letters. The only file that it writes is `hub.scheme`, with the theme that you keep. At its end the terminal is as before. `kill -9` leaves it broken: then type `reset`, or open a new window. A script gets an error and the exit code 2, because it needs a terminal. For a script there is [`t3th3r status --line`](#in-the-terminal).

#### Color themes in the terminal

**Press `t` to choose one of [the twelve themes of the page](#color-themes).** The list opens at the lower right, and the numbers behind it go on.

![The same three invented machines in the terminal in four themes: Dracula, Night Owl, Gruvbox Dark and Light Modern](docs/images/watch-themes.png)

- **The view changes at once.** `t` goes to the next theme, and the arrows go through the list.
- **Enter keeps the theme** on the computer that the list names. Over SSH that is the one with the hub, not the one in front of you. Its page and its other open terminals stay as they are, and the next start of `watch` has the new theme. If the file cannot be written, the theme counts until you end the view.
- **Esc brings the old one back.** `q` ends the view and keeps nothing.
- **For one start only,** type the name: `t3th3r watch --scheme night-owl`. With a wrong name you get the list of all names and the exit code 2.
- **With 256 colors** the themes are less exact, and [most dark ones look alike](docs/themes.md#in-the-terminal). With `NO_COLOR` there is no list.
- **In tmux over SSH,** two bars can look the same. tmux sets `COLORTERM` itself since version 3.6, so `watch` sends all colors, and tmux replaces them with the nearest of 256. If your terminal has 16 million colors, put `set -as terminal-features ',*:RGB'` into `~/.tmux.conf`, load it and attach again. If it has only 256, start the view with `COLORTERM= t3th3r watch`.

The line of [`t3th3r status --line`](#in-the-terminal) keeps its own colors.

### In tmux and Claude Code

**tmux** can show the line at the bottom right, and asks again every 5 seconds. Put this into `~/.tmux.conf`, and load it with `tmux source-file ~/.tmux.conf`:

```
set -g status-interval 5
set -g status-right-length 1000
set -g status-right '#("$HOME/Library/Application Support/T3TH3R/bin/t3th3r-hub" status --line --tmux --width #{e|-|:#{client_width},24})'
```

The 24 places are for the names of your windows. If they are cut, take a higher number. Or give the line a row of its own, with more room. Then take these lines instead:

```
set -g status-interval 5
set -g status 2
set -g status-format[1] '#("$HOME/Library/Application Support/T3TH3R/bin/t3th3r-hub" status --line --tmux --width #{client_width})'
```

tmux shows only the last line of a call, so `--line 2` does not help here. If signs come as `_`, tmux does not know that your terminal has UTF-8: start it with `tmux -u`, or set `LANG` on the computer with the hub, such as `LANG=en_US.UTF-8`.

**Claude Code** can show it [below its input](https://code.claude.com/docs/en/statusline). Add the part `"statusLine"` to `~/.claude/settings.json`. If there is no such file yet, this is all of it:

```json
{"statusLine": {"type": "command", "refreshInterval": 5,
  "command": "\"$HOME/Library/Application Support/T3TH3R/bin/t3th3r-hub\" status --line 2"}}
```

- **If the file has other settings,** keep them. Put `"statusLine": {…}` between its outer braces, with a comma between it and the next setting.
- **If you already have a status line there,** do not replace it. Add the call as the last line of your own script. Each line that the script prints is a row of its own.
- **T3TH3R does not read** what Claude Code tells the script about your session.
- **With `"padding": 2` in this setting,** add `--width $((COLUMNS - 8))` to the command: 4 places are for Claude Code, and the padding counts on both sides.

### What an agent sends

**A paired agent sends only to the hub that it was paired with.** It sends nothing to any other server, uses no proxy and follows no redirect. On its own computer it also [asks the model servers](#a-paired-agent-asks-by-itself).

- **Each second:** the newest snapshot, with all the fields under [Read a snapshot](#read-a-snapshot), also [the names of programs](#programs) unless you [stop them](#send-no-names-of-programs), and the model servers unless you [stop those](#send-no-names-of-models). In a test on a Mac this was a little over 4 KB each time, with about 0.8 KB for the programs. An Ollama with two loaded models adds about 0.3 KB. So it is about 0.4 GB in a day. [In a pause](#pause) it is the last snapshot again and again, without the programs and the model servers.
- **Of each model server that it [asks](#a-paired-agent-asks-by-itself) on its computer, so far only Ollama and LM Studio, also of one that another account runs:** the kind, the port, whether you added it, the version if it says it, whether it answers, how many models are on the disk, and when it last said which ones are loaded. **Of each loaded model:** its name, the most text that it can take, and its memory if the server says it reliably. No paths, prompts or answers, and no names of models that are only on the disk. With LM Link, LM Studio also lists models that run on linked computers. If a server stops answering, the names of its models go away after two minutes. Of a port that you added it also says that nobody answers there. All this is part of the snapshot of each second, and you can [see it yourself](#model-servers-in-a-snapshot).
- **Every 10 seconds:** a step with the number, the sum, the lowest and the highest value of each reading, and when the samples were taken, how long the computer slept and how long the agent was paused. The hub stores these steps in its database. Of the snapshots it keeps the newest one and the values of the last 5 minutes, only in memory. The hardware in it also goes into the database, so that the hub still knows it after a restart: the model, the processor and the GPUs with their PCI addresses, the memory, the system version and the version of the agent. **The lists of programs and of model servers are never in the database, in the history or in a log.** The hub keeps only the newest ones of each machine, in memory.
- **Once, when you pair:** the code, the name of the computer and the random ID from `agent.node`.
- **Where to:** only `127.0.0.1` or an address in your Tailscale network. Before it sends anything, the agent checks that this machine still has the Tailscale address with which it paired. So the token does not go into another network with the same addresses.

**If the hub is away, the steps wait in memory,** up to 8 MB. That is about 36 hours for a machine with 15 series, such as the CPU usage or the power of one GPU. From about 25 series on, such as a PC with four NVIDIA cards, it is less than 24 hours. When there is no more room, the oldest steps go first. If the agent ends, everything that still waits is lost. The agent tries again after 1, 2, 4, 8 and then every 10 seconds, and the hub stores no step twice.

To stop it:

| What | How |
| --- | --- |
| Only the names of programs | [Create `agent.no-programs`](#send-no-names-of-programs) in the data folder. |
| Only the model servers | [Create `agent.no-servers`](#send-no-names-of-models) in the data folder. The agent then also asks none. |
| For a while | There is no switch for that. [In a pause](#pause) the agent takes no new samples, but it sends its last snapshot again each second. To send nothing, delete `agent.token` as in the next line, and pair the machine again later. |
| For good, on the machine | Delete `agent.token` in the data folder. The agent stops sending with the next sample. With the one after it, it forgets the steps that still wait, and one sample later it asks no model server any more. In a pause each second counts like a sample. If the hub hangs, all this can take 15 seconds longer. The token is still valid, so also use the next line. |
| For good, at the hub | `t3th3r hub revoke NAME`. The hub then takes nothing more. **But the agent tries again every 10 seconds,** until you pair it again or delete `agent.token`. Each try has its newest snapshot, also with the names of programs and models, and the hub refuses it without reading it. The agent also goes on asking its model servers. To send nothing, delete `agent.token`. |

### What can reach it

The hub listens on port 7433 of two addresses: `127.0.0.1`, and the address of this computer in your Tailscale network. It looks for the second one every 5 seconds, so you can switch Tailscale on later. **It does not listen in your local network or on the internet.**

- **On the same computer** every program and every account can open the page. **Over Tailscale** every device can, if the rules of your network allow it. The page itself has no data.
- **To store something, a machine needs a token, and so does a browser to read something.** Each gets one for a code from `hub pair`, a browser as a cookie. A machine cannot read with its token, and a browser cannot store anything. The token works only from the address that the device had when it paired. The database holds only the SHA-256 of a code or a token.
- **A paired browser can read all machines,** also their last 7 days, the names of programs and loaded models, your price of electricity, and [the tokens of each day](#read-the-tokens-of-each-day).
- **Every program of your account on the computer with the hub can read the same.** For [the terminal](#in-the-terminal) the hub writes a token into the file `hub.viewer`, a new one at each start. It works only on this computer and cannot change anything. Such a program could already read the database. Only the lists of programs and of model servers are new for it, because they are never in the database.
- **Use only the address with numbers.** The hub refuses requests for a machine name or through `tailscale serve`. On the same computer `localhost:7433` works too.
- **The hub has no encryption of its own.** Tailscale encrypts everything between two machines.
- **An agent cannot check who answers on port 7433, and a browser cannot either.** While the hub is not running, another account on the same computer could take the port. It would get the tokens, the cookies, the newest readings and the names of programs and models, and it could make the agents drop the steps that still wait. So run the hub only on a computer whose accounts you trust.
- **Open the page on another device only while Tailscale is on there.** Otherwise the network that you are in could answer at the address of the hub. It would get the cookie, and it could leave a changed page in the browser.
- **Other programs on the computer with the hub:** a browser sends a cookie to every port of a computer. The one of the hub goes only to paths below `/t3th3r`, so another program does not get it by accident. A program that wants it can still get it if you open its page there.
- **Another website in your browser** cannot pair, store or read anything. The same is true for a page from another program on the same computer. The hub refuses most of their requests, and the browser does not give them the answers to the others. Such a page can open a link with a wrong code, but the hub gets a code only after you click `Pair this browser`.
- The firewall of macOS or Windows can ask you whether other machines may reach the hub. This has not been tried yet.

`hub run --listen IP:PORT` listens only on that address, and you can use it up to three times. It is meant for tests, because agents use only the two normal addresses. `hub pair` still prints those two. On another address nothing is encrypted, so others in that network can read what the machines send, also their tokens. They could also read the cookie of a browser, and with it everything that the hub knows about your machines now and in the last 7 days, and the tokens of each day.

### Files of the hub

| | macOS | Windows |
| --- | --- | --- |
| Program | `~/Library/Application Support/T3TH3R/bin/t3th3r-hub` | The one that you start |
| Data | `~/Library/Application Support/T3TH3R/` | `%LOCALAPPDATA%\T3TH3R\` |
| Log | `~/Library/Logs/T3TH3R/hub.log` | `%LOCALAPPDATA%\T3TH3R\logs\hub.log` |
| Job | `~/Library/LaunchAgents/t3th3r.hub.plist` | None |

In the data folder, `hub.db`, `hub.db-wal` and `hub.db-shm` together are the database. The empty file `hub.lock` makes sure that only one hub uses it. **The database holds the names of your machines and of the paired browsers, the Tailscale addresses of both, the hardware and the readings of the machines, your price of electricity, and [the tokens of each day](#read-the-tokens-of-each-day) with the names of the models that Claude Code used, so keep it private.** It never holds the lists of programs and of model servers. But if Claude Code has used a model on your own computer, the database has the name of that model too. `hub.viewer` has the address of the hub and the token for [the terminal](#in-the-terminal), which counts until the hub ends. `hub.scheme` has the name of [the color theme in the terminal](#color-themes-in-the-terminal), after you have kept one. On a Mac only your account can open these files.

The log has the same size and times as [the log of the agent](#the-log). It holds when the hub started, its version and process number, its port, whether it found Tailscale, pairings, errors, and how many requests, buckets, series or days of tokens it refused and why. It holds no names, addresses, codes, tokens, readings or prices, and no numbers of tokens.

### Limits of the hub

- It keeps values for every 10 seconds for 7 days and values for every 5 minutes for 400 days. A machine can send what it measured in the last 7 days.
- It keeps the tokens of each day for 400 days, with at most 40 models for each machine and day. A day of Claude Code never changes once it is stored, because Claude Code can delete old sessions, and then a later count is too low. A day of Codex follows each new answer.
- One machine can store at most 150,000 steps of 10 seconds in 8 days, and at most 200 different series, such as the CPU usage or the power of one GPU. Normal use needs less than half of the steps and about 15 series. By calculation even a machine that sends false readings on purpose uses less than 4 GB, and it needs 400 days for that.
- One device can have 16 open connections, and all devices together 64 for each address of the hub. If a device takes nothing of an answer for 30 seconds, it loses that connection. The system of the hub computer decides that. On a Mac a reader that took about 270 KB in 30 seconds lost its connection too.
- One browser can have 4 open streams, and one device 8. One more ends the oldest. A reader that is too slow falls behind, and what it gets can be some minutes old. Then it loses its connection. A browser connects again by itself and has the newest state. A reader that stops for a while and then goes on gets the old states first, and after a longer stop it misses some. With gzip the network holds many more of them for it, in a test on a Mac about 23 minutes of three machines instead of 48 seconds. Until then it misses none and keeps its connection.
- The newest state shows at most 32 GPUs of one machine, and it cuts names after 128 bytes and short words, such as the source of a reading, after 32.
- An answer with the history has at most 32 series, 1,000 points for each of them and the newest 1,000 breaks. The requests of one browser for it and for the tokens of each day wait for each other, so one browser cannot keep the database busy for the others or the agents.
- It starts when you sign in, not when the computer starts. While the computer sleeps, nobody can reach it.
- **An older version of the program does not open the database of a newer one.** The first start of this version changes a database from before, and there is no way back. If you may want to go back, stop the hub first and copy `hub.db`, `hub.db-wal` and `hub.db-shm`. To go back, stop the hub, delete these three files, put all your copies in their place, and install the old program again. Never put `hub.db` alone beside a newer `hub.db-wal`, because that can break the database.
- There is no background hub on Windows, and no hub on Linux yet.

### Check a run of 24 hours

This script reads the database of the hub and says whether your machines were measured for 24 hours without a gap. It needs Python 3.12 or later, is part of the source checkout and runs on the computer with the hub.

**Result in December 2026: three machines passed it together, so the check of M2 is done.** Two Macs and a Windows PC sent to one hub over Tailscale from 26 to 27 December, in one piece and without a pause.

| | Mac with M4 | Mac with M1 | Windows PC |
| --- | --- | --- | --- |
| Seconds awake with a sample | 100.00% | 100.00% | 99.99% |
| Samples with CPU usage | 100.00% | 99.99% | 99.99% |
| Longest time awake between two samples | 1.1 s | 1.1 s | 1.7 s |
| Restarts and missing sample numbers | 0 | 0 | 0 |

The Mac with M1 was asleep when the hours began. Its agent measured that sleep as 6 min 44 s, and the log of macOS says 6 min 47 s. **The PC did not sleep, and no computer restarted,** so this run shows neither. It is a small sample: three machines, one day and one network.

To check your own machines, first write a file, for example `run.json`, with the time when the run begins and the names that the hub gave to the machines. All of them must already send at that time.

```json
{"began": "2026-01-31T08:00:00Z", "machines": ["A Mac", "A PC"]}
```

Then call the script as often as you like. While the run goes on, it shows how many hours are counted and left, and whether something has failed already.

```sh
python3 -B scripts/check_m2_gate.py ~/Library/"Application Support"/T3TH3R/hub.db run.json
```

To pass, each machine must have:

- no restart of the agent or the computer, and no missing sample number
- at most 5 seconds awake between two samples, or 30 seconds if the computer slept in between
- samples for at least 99% of the seconds awake, and CPU usage and used memory in at least 99% of the samples
- at most 20 minutes of sleep in the counted hours. More gives no result, because then the machines were not awake together for long enough.

**You can [pause an agent](#pause) during the run if you announce it.** The hours then stand still for all machines, and 8 of them must be in one piece without a pause. Write a line like these into a file just before you create and just before you delete `agent.pause`, with the time of the computer with the hub, and add `--pauses pauses.jsonl` to the command. The script accepts a pause only if both lines are within 5 seconds of what the agent did. If you have to try more than once, write a new line for each try, or the other command if you give up. Of lines that follow each other within 25 seconds, only the last one says what came out of it.

```json
{"at": "2026-01-31T12:00:00Z", "machine": "A PC", "command": "pause"}
{"at": "2026-01-31T12:30:00Z", "machine": "A PC", "command": "resume"}
```

The exit code is 0 for a pass, 1 for a broken rule and 2 if there is no result, or not yet. `--state` shows only the hours, and `--help` describes everything else. The script works on a copy that it deletes at the end, so the hub can go on. Its output contains the names of your machines. Call it within 7 days after the beginning, because the hub keeps the values of 10 seconds no longer.

### Remove the hub

```sh
target/release/t3th3r hub uninstall
```

This also deletes `hub.viewer` and `hub.scheme`. If you have only used `hub run`, there is nothing to uninstall, and you can delete these two files yourself. The token in the first one no longer counts.

**The history stays.** If you do not need it, delete `hub.db`, `hub.db-wal`, `hub.db-shm` and `hub.lock` in the data folder afterwards, and `hub.log` and `hub.old.log` in the log folder. Never delete these files while a hub is running.

## Read a snapshot

The agent prints snapshot format 2.

| Field | Meaning |
| --- | --- |
| `version`, `agent_version`, `platform` | The format number `2`, the version of the agent, and `macos`, `windows` or `linux` |
| `run_id`, `seq` | A random ID for this run of the agent, and the number of the sample in it, starting at 1 |
| `taken_at_unix_ms` | The time of day at the end of the sample |
| `boot_ms`, `awake_ms` | Time since the last restart, with and without sleep. Measure the time between two samples with these, because the time of day can be changed. |
| `device` | System version, model, processor name, and `laptop` or `desktop`. Each has its source, or is `null` if unknown. |
| `metrics` | The readings of the whole machine |
| `gpus` | One entry for each GPU, with a `key`, a `name` and its own `metrics`. The key is `apple` on a Mac. On Windows it is the PCI address, which normally stays the same after a restart. |
| `programs` | [The programs that use the most](#programs), on Apple Silicon and on 64-bit Windows: in what a paired agent sends, and with `--programs` |
| `servers` | [The model servers of this computer](#model-servers-in-a-snapshot) and their loaded models: in what a paired agent sends, and with `--once --servers` |

Each reading has a unit, a source and one of three states:

| Status | Fields and meaning |
| --- | --- |
| `measured` | A value and its observation time |
| `estimated` | The same, but the value is calculated from other readings or from an energy counter |
| `unavailable` | No valid value. `reason` says why, and `attempted_at_unix_ms` says when the agent tried. |

**A reading that is missing altogether is different.** It means that the agent has no way to read it on this machine. A Mac without a fan has no `system_fan_speed`, for example. A measured zero is a real reading.

| Reason | Meaning |
| --- | --- |
| `no_window` | A rate needs two good reads that are 0.5 to 10 seconds apart. This sample or the one before had none, or in between the computer slept or its time of day was changed. |
| `not_present` | The system says that this part or counter does not exist |
| `no_driver` | The NVIDIA driver or its library is missing |
| `access_denied` | The system did not allow the read |
| `incomplete` | A part is missing, so the value could be wrong |
| `out_of_range` | The value is impossible |
| `read_failed` | The read failed for another reason, or a counter that should be there gave no value |
| `system_default` | Only for `gpu_wired_limit`: nobody has set a limit |
| `switched_off` | Only for `programs` and `servers`: somebody does not want to send [the programs](#send-no-names-of-programs) or [the model servers](#send-no-names-of-models) |
| `not_yet` | Only for `servers`: the agent has not asked them yet. It says so for the first seconds after its start, after a pause, after the computer slept and after somebody deleted `agent.no-servers`. |

Times are Unix milliseconds. Every rate has `window_start_unix_ms` and `observed_at_unix_ms` for the start and end of its window. These are `cpu_usage`, `active_residency`, `busiest_engine_usage` and all power readings except `system_power` and `board_power`. The other readings have only the observation time.

Later versions can add fields, sources and reasons to format 2, so ignore what you do not know. A change to anything that exists gets a new format number.

**The two GPU percentages mean different things.** On macOS, an `active_residency` of 100% means the GPU spent the full window in a performance state. Even light work can keep it there. On Windows, a `busiest_engine_usage` of 100% means the busiest engine was fully utilized, which could be a video or graphics engine. Neither establishes compute saturation, spare capacity or a basis for workload placement. Do not rank machines by comparing these percentages.

### macOS

- CPU usage is the busy share of Mach CPU ticks across logical cores. The agent reads the ticks of each core. macOS limits how often the shared system totals refresh, so other monitors can make those out of date. If a running core has no new ticks, or the ticks differ from the elapsed time by more than 5%, the reading is unavailable. Cores that are switched off may have no new ticks. RAM used follows Memory Used in Activity Monitor. It is installed RAM minus free and file-backed pages, using the kernel page size. RAM reserved at startup and purgeable app memory count as used, so the figure is higher than app, wired and compressed memory added together. See [Activity Monitor memory definitions](https://support.apple.com/guide/activity-monitor/view-memory-usage-actmntr1004/mac) and [Apple’s vm_stat source](https://github.com/apple-oss-distributions/system_cmds/blob/main/vm_stat/vm_stat.c).
- Uptime counts all time since the last restart, including time asleep, as on Windows. Its source label is `macos_process_info`, although the agent reads a system clock. [Thermal state](https://developer.apple.com/documentation/foundation/processinfo/thermalstate-swift.enum) uses 0 for nominal, 1 for fair, 2 for serious and 3 for critical.
- `memory_pressure` reports the [XNU pressure signal](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_memorystatus_notify.c) as a level. The agent maps normal to 0, warning (including urgent) to 1 and critical to 2. Activity Monitor draws a graph. Its height and color have no numeric conversion in this agent.
- On native Apple Silicon builds, `gpu_wired_limit` reads the [configured GPU wired memory override](https://github.com/ml-explore/mlx-lm#large-models) at `iogpu.wired_limit_mb`. Positive settings are [whole MiB](https://github.com/jundot/omlx/blob/main/omlx/process_memory_enforcer.py), reported in bytes. Zero selects the system default, so the reading is `unavailable` with the reason `system_default`. The effective limit may differ from a setting. The agent never substitutes [Metal’s recommended working set](https://developer.apple.com/documentation/metal/mtldevice/recommendedmaxworkingsetsize) or treats shared physical RAM as dedicated GPU capacity.
- The model, the macOS version and the processor name are `macos_sysctl` values. A Mac is a `laptop` if the I/O Registry lists a built-in battery.
- Memory pressure and the wired limit are `macos_sysctl` point readings with separate timestamps. Each adds one read per sample where supported. These kernel and driver interfaces can change. A failed read or an unexpected size gives `read_failed`. An unknown flag or a negative limit gives `out_of_range`. A sandbox can also block swap. Macs have no dedicated GPU memory, so there is no reading for it.

#### Apple Silicon GPU

An Apple chip has one GPU, so `gpu_count` is 1 and `gpus` has one entry with the key `apple`. Its name and its number of `cores` come from the I/O Registry (`macos_ioregistry`). Apple does not document these values. If the registry does not list the GPU, `gpu_count` and `cores` are `unavailable` with `not_present`, and the other GPU readings still work.

**An Intel Mac, or an Intel build on Apple Silicon, has no GPU entry and no `gpu_count`.** The wired limit and all power, fan and temperature readings are missing there too.

#### Apple Silicon GPU residency

`active_residency` shows how much of the time the GPU was switched on. Native Apple Silicon builds use the private system IOReport interface (`macos_ioreport`). The agent measures the percentage of [GPU state time](https://github.com/apple-oss-distributions/xnu/blob/main/iokit/IOKit/IOReportTypes.h) outside `OFF`, without weighting by clock frequency. It subscribes to one GPU performance-state channel and reads it once per sample, with its own timestamps. The agent starts no extra process and requests no elevated access.

For recurring samples, use one `--count` command. The agent checks for the sampling function and a valid clock ratio before looking up GPU channels. The setup happens before the first read and stays for the whole run. The agent expects a value from the residency and the GPU energy counter, and from the chip counters below if the chip has them. If the read of one of them fails in three samples in a row, the setup is repeated as described under [Build and run](#build-and-run), and the others keep their windows. Repeating `--once` pays the setup cost every time.

**Startup can exceed the 1% CPU budget even in an optimized build.** The first output includes channel lookups and subscription setup. The `cpu_usage` field measures system activity over a separate window. Check the agent's launch cost separately from sustained CPU usage and peak memory. The [macOS overhead check](docs/m1-accuracy.md#check-agent-overhead-on-macos) uses a local optimized binary and discards snapshot output.

The collector requires one `GPUPH` channel with `OFF` followed by `P1` through `P15`. A missing interface, denied access, partial subscription, unknown layout, stale or inconsistent counters, or a clock discontinuity leaves the reading `unavailable`. Zero requires a valid interval entirely in `OFF`. The [validation procedure](docs/m1-accuracy.md) explains why this field is outside the Activity Monitor comparison.

#### Apple Silicon GPU power

`core_power` is an **estimate of average GPU power in watts**. The agent selects one [GPU Energy counter](https://github.com/kennss/SiliconScope/blob/main/docs/ioreport-channels.md) in the system Energy Model and skips the individual components. It has a separate IOReport subscription and reads it once per sample. It divides the change in nanojoules since the read before by the time in nanoseconds between the two counter updates. The exported window marks the two reads.

The status is `estimated` with source `macos_ioreport` or `unavailable` when access, scope, units, counters or timestamps cannot be verified. A fresh unchanged counter can yield 0 W. A frozen timestamp cannot. Power and residency can be available independently.

Use this estimate for local GPU trends. It cannot establish chip power, wall power, energy cost or efficiency across machines.

#### Apple Silicon CPU, Neural Engine and chip power

`cpu_power`, `ane_power` and `chip_power` are **estimates of average watts** over the same window as the `core_power` of the GPU, apart from a few milliseconds. `chip_power` is the whole chip with its memory, so **do not add the other three to it**. The status is `estimated` with source `macos_ioreport`.

- On macOS 27 the named CPU and Neural Engine counters [stand still for many minutes and then jump](https://github.com/vladkens/macmon/issues/76). The agent reads the counters of Apple's performance controller instead, which keep running. macOS does not list or document them. Their numbers and their meaning come from [macmon's analysis of Apple's kernel](https://github.com/vladkens/macmon/blob/main/docs/clpc-discovery.md), not from Apple.
- The numbers belong to a chip and to a version of macOS. The agent knows them for the base M1, M2, M3 and M4 on macOS 27. On every other chip, on another version of macOS and in a virtual machine the three readings are missing.
- The macOS kernel gives no value for a number that it does not know. On an M4 it refused every one of several hundred wrong numbers. If one of the four counters is missing, all three readings are `unavailable`.
- The same controller has a GPU counter. In every sample the agent compares it with `core_power`. If they differ by more than a quarter plus 0.5 W, or if `core_power` has no value, all three readings are `unavailable`. They are also `unavailable` if the two reads come from different counters, if the CPU or chip counter stands still, if the chip is lower than its parts, or if it is not between 0.01 and 200 W. The GPU check says little while the GPU is idle, and nothing checks the Neural Engine counter in this way.
- On an M4 each value followed its own load: CPU, GPU and Neural Engine. On an M1 and an M4 `system_power`, which comes from another part of the Mac, rose and fell with `chip_power` about one second later. The M2 and M3 numbers have not been tried on a real Mac yet.
- The counters have no time of their own. If the read takes more than 20 ms, because every processor is busy, the three readings are `unavailable`. On an M4 the GPU counter refreshes about every 33 ms and the others about every 13 ms, so a short burst can count in the next second. A counter that stands still for only a part of the window gives a value that is too low, and the agent cannot notice that. A zero for the Neural Engine means that its counter did not move while the others did. That is normal, because this part is off most of the time.

The controller key `PHPC` is only [an estimate of the heat of the chip](https://github.com/torvalds/linux/blob/master/drivers/hwmon/macsmc-hwmon.c), so the agent does not use it. `processor_power` on Windows leaves out the memory, so do not compare the two.

#### Apple Silicon whole-Mac power

`system_power` is the power that the whole Mac draws, in watts. It is the controller key `PSTR`, which Linux calls [Total System Power](https://github.com/torvalds/linux/blob/master/arch/arm64/boot/dts/apple/hwmon-common.dtsi). The source is `macos_smc`, with its own pass and the same 100 ms limit as the fan speed below.

- It is measured on the low-voltage side. The power from the wall is higher by the loss in the power supply or charger. For electricity cost, treat it as a lower bound.
- On an M4 each value repeated the input power of about one second earlier. macOS publishes its own figure for the power draw once a minute. On an M1 and an M4 the two differed by less than 1 W in nine of ten comparisons. In the tenth the load was changing. In most [published readings](https://github.com/dkorunic/iSMC/tree/master/internal/reports) it is close to input volts times amps on a desktop, and to battery volts times amps on battery. A few differ clearly, as they can when the load changes within that second. While a battery charges, the charging power is left out.
- It includes everything the Mac feeds, such as its own display and USB devices. An external display with its own plug is not included.
- The controller updates it about once a second, so it is one to two seconds behind. It has not been compared with a power meter yet.
- It is not `chip_power`, but contains it. A missing key, a zero or an impossible value makes it `unavailable`. A Mac Studio with M5 Ultra [reports 0 for this key](https://github.com/metaspartan/mactop/pull/96), so it has no reading there.

#### Apple Silicon system fans

`system_fan_speed` is the highest **system fan** reading from the system management controller (SMC), rounded once to whole RPM. The `macos_smc` point timestamp marks the end of the pass. A complete reading can be zero. The controller can also report a speed floor. These readings cannot establish physical blade motion or the speed of a GPU fan.

The agent opens one short private AppleSMC connection for this reading. It asks only for [fan count, actual speeds and maximum speeds](https://github.com/sebhildebrandt/macos-smc/blob/main/docs/smc-keys.md). It never lists keys, changes fan settings or requests additional privileges. The pass includes at most 44 metadata and data requests with no extra wait. The 100 ms freshness limit includes time asleep. A slower pass yields no reading. OS calls can take longer.

A fan at full speed can run slightly above its rated maximum, so the agent accepts readings up to 10% over it. On a Mac without a fan the reading is missing: the controller reports zero fans or has no key for the number of fans. A changed count, an unknown layout, denied access or any invalid fan makes it `unavailable`.

#### Apple Silicon die temperature

`die_temperature` is the hottest CPU or GPU die sensor in °C, in tenths. It comes from the same controller (`macos_smc`) in its own pass with the same 100 ms limit. The agent knows the sensors of the base M1, M2, M3 and M4. On any other chip and in a virtual machine the reading is missing.

- The controller lists each sensor several times: as read, and again with a [fixed margin added](https://github.com/dkorunic/iSMC/blob/master/src/temp.txt). While a part of the chip is off, the plain key shows 0 and the other key shows only the margin. The agent uses the plain keys. Many tools show the key `TCMz` as the CPU temperature. It includes the margin and read 10 to 25 °C higher on an M4, so the numbers differ.
- The names of the sensors change with every chip, and no single key works on all of them. The agent therefore has one fixed list per chip. A new chip has no temperature until its sensors are known, instead of a wrong one. The M1 and M4 lists were checked on real Macs. The M2 and M3 lists come from [published readings](https://github.com/dkorunic/iSMC/tree/master/internal/reports).
- The controller updates the values about once a second. The plain key is not the peak of that second, so a short peak can be higher. A sensor that reads 0 belongs to a part that is off, so the agent skips it. One missing or impossible sensor makes the whole reading `unavailable`, because it could hide the highest one.
- It covers the CPU and GPU only. Memory, storage, battery and case are not included. The sensors that macOS calls `PMU tdie` sit in the power management chips, so the agent does not use them.

### Windows

- The model and the processor name come from the registry (`windows_registry`), and Windows itself says whether the PC is a laptop (`windows_power`). A tablet counts as a laptop.
- CPU usage measures processor busy time. Windows builds and Task Manager views can differ in how they calculate utilization. RAM used is OS-usable physical memory minus available memory. [Uptime](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-gettickcount64) includes time asleep.
- The performance counters (PDH) stay open for the whole run. If one keeps failing, the agent opens only that one again, as described under [Build and run](#build-and-run). A failed or slow refresh costs the rate of this sample and of the next one. A slow refresh is no reason to open a counter again. Very rarely Windows cannot read its counter names when the agent opens a counter. The agent then tries again, up to three times in all.
- The agent reads UTC and the time since the last restart immediately before and after each live [PDH refresh](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhcollectquerydata). It uses the midpoint for each endpoint of the CPU, GPU and processor power rates and for the dedicated memory usage point. This bounds the collection time independently of local time zones and daylight saving changes. The provider's internal update time can differ. Failed calls, reversed clocks or refreshes over 100 ms on any of these clocks leave that reading unavailable.
- The agent [enumerates adapters](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/nf-d3dkmthk-d3dkmtenumadapters2) once per sample through Windows GDI32. It counts each physical GPU in a linked group separately and skips software and display-only adapters. The inventory is bounded to 256 adapters and 256 physical GPUs. Handles close within the sample. There is no extra sampling interval.
- Every GPU has its own entry in `gpus`, and **each one stands alone:** if a reading of one GPU fails, the others keep theirs. The [key](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_adapteraddress) is the PCI address, such as `0000:01:00.0`. Further GPUs in a linked group get `#1`, `#2` and so on after it. The agent never invents a key. It leaves out a GPU without an address, or two adapters with the same one, and then `gpu_count` is `unavailable` with `incomplete`. The same happens after the first 64 GPUs.
- `vram_total` is a `windows_d3dkmt` point reading in bytes. On Windows 10 version 1703 or later with [WDDM 2.2 segment queries](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_segmentgroupsizeinfo), the agent adds [dedicated video and dedicated system memory](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_segmentsizeinfo) of the GPU. It excludes shared memory, overlapping local memory and budgets. An integrated GPU can have zero dedicated capacity.
- PDH provides the dedicated bytes in use (`vram_used`) and the utilization (`busiest_engine_usage`). For utilization the agent sums distinct process contributions per physical engine and reports the busiest engine of each GPU. It works these out from the raw busy times of both refreshes, so a program that starts to use a GPU in between counts from zero. See [Microsoft’s Task Manager GPU design](https://devblogs.microsoft.com/directx/gpus-in-the-task-manager/).
- The agent skips compute-only devices: neural processors, and graphics cards in a mode without graphics. It ignores counter rows of adapters outside its GPU inventory. The reading of a GPU is unavailable if that GPU has no rows, one of its rows is invalid or duplicated, its usage exceeds a known capacity, or one of its engines was busy for over two seconds longer than the window lasted. Windows normally stops GPU work after two seconds. A row that names no adapter could belong to any GPU, so it makes this reading `incomplete` for all of them. Windows books GPU work when it ends, so a fully loaded engine can pass 100% for one window. The agent reports 100% then. A neighbouring window can read low for the same reason, and work of a process that ends inside the window is missing. Averages over several windows are more reliable than one. A missing capacity query alone leaves valid counters usable. PDH can omit individual processes. Confirm scope and driver support during physical validation.

#### Windows GPU sensors

On Windows 10 version 1803 and later, the agent requests [WDDM 2.4 sensor capabilities](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_adapter_perfdatacaps) and [current performance data](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_adapter_perfdata) during the same inventory pass. Each physical GPU adds at most two queries and no additional wait. The `windows_d3dkmt` point timestamp marks the end of the pass. A driver's internal sensor refresh time can differ.

- `temperature` is the main sensor of the GPU in °C, in tenths. The agent accepts 0.1–200 °C as a broad data check. It never substitutes a threshold for a reading or clamps at the throttling point.
- `fan_speed` is the main fan of the GPU in RPM. Zero means that this fan reports no speed, which is normal for a cool graphics card. The measured speed can pass the rated maximum, up to twice its value.
- If the driver offers no such sensor, the reading is `unavailable` with `not_present`. This is normal for an integrated GPU without a fan, and it can happen with an old driver. The agent says so only if the reading and its limit are both zero, or if the driver answers that it does not support these queries. A failed query gives `read_failed` or `access_denied`, and an impossible value gives `out_of_range`. The power-state flag in the same data is ignored: a graphics card can report it as off under full load. These readings describe GPU hardware only.

#### NVIDIA GPU power on Windows

`board_power` is the power draw of one card in watts, as the NVIDIA driver reports it. **Only NVIDIA GPUs have this reading.** The status is `measured` with source `windows_nvml`. The agent reads it through [NVML](https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlDeviceQueries.html), the library that comes with the driver and that `nvidia-smi` uses too. It loads `nvml.dll` only from the Windows system folder and only if there is an NVIDIA GPU, and keeps it loaded. If no card gives a value, it is loaded again by the same rule as the performance counters. It changes no settings. The PCI address connects the two lists of GPUs.

- On recent cards the driver reports an average of about one second. That average does not line up exactly with the window of `busiest_engine_usage`.
- If Windows does not say who made a GPU, this reading is `unavailable` with `read_failed`.
- Without the NVIDIA library the reason is `no_driver`. That is also the case with an older driver that keeps `nvml.dll` under Program Files. If the driver does not list the card, the reason is `not_present`.
- The driver does not say which card in a linked group a number belongs to, so only the first one has a value and the others are `incomplete`. NVIDIA cards in a mode without graphics have no entry in `gpus`, and so no power reading either.
- A driver query can wake a sleeping laptop GPU.
- Do not compare it with `core_power` on a Mac, which is an estimate and leaves out the memory and the rest of a card.

The WDDM power field is in tenths of a percent, so the agent does not use it. AMD and Intel graphics cards have no power reading yet.

#### Processor power on Windows

`processor_power` is the average power of the whole processor chip in watts, and `cpu_power` is the part that its cores use. **Do not add the two.** The status is `estimated` with source `windows_pdh`, because [many processors calculate these values](https://arxiv.org/html/2108.00808v2) instead of measuring them.

- The agent reads the `Energy Meter` performance counters that Windows itself provides. They need no extra driver and no administrator rights. Microsoft does not document this counter set, so it can change. In a check on a PC with an AMD processor, the agent and the Windows counter gave the same watts.
- Several processors are added up. A sum is unavailable if a processor has some counters but not the needed one, if its counters stand still, or if a row is invalid or present in only one of the two reads. The agent cannot notice a processor or core for which Windows lists no counters at all.
- The package usually contains integrated graphics. It does not contain graphics cards, and separate memory counters are left out. This is not the power at the wall socket.
- The names for Intel processors come from [the Chromium source](https://chromium.googlesource.com/chromium/src/+/refs/heads/main/components/power_metrics/energy_metrics_provider_win.cc) and are not yet tested on such a PC. Some PCs use other names, or have no counters or no rows in them, for example most virtual machines. Both readings are `unavailable` there, usually with `not_present`.

#### Page file use on Windows

`page_file_used` is the space in use in [all page files](https://learn.microsoft.com/en-us/windows/win32/api/psapi/nf-psapi-enumpagefilesw), with source `windows_page_file`. Task Manager does not show this number. Its **Committed** value also counts memory that Windows has promised to programs, so it is much higher.

### Programs

```sh
cargo run --locked -- agent --once --json --programs
```

What a paired agent sends has the field `programs`, and with `--programs` you see the same list yourself: **the names of up to ten programs with their CPU usage and memory,** the five with the highest CPU usage in `by_cpu` and the five with the most memory in `by_memory`. It has no arguments, paths, window titles or names of documents. The name of a program can still tell something about you, so keep the output private.

**Every paired browser sees these names, for all machines,** unless you [stop them](#send-no-names-of-programs). The background agent reads the list also without a hub, but then it sends nothing. It keeps the names of all programs that it finds only in memory, and a paired agent sends at most ten of them with each snapshot. With `--once` and `--count` and without `--programs` it does not read this list. On Linux and on an Intel Mac the field is always missing, and the option changes nothing.

- **On a Mac only the programs of your account are in the list,** so `scope` is `account`. On Windows it has the programs of all accounts of the PC, also the services of the system, so `scope` is `machine`.
- **All processes with one name are one program.** All Python programs look the same, and so do all programs that run in Node.js.
- **The lines do not add up to `cpu_usage`.** Programs that start and end between two reads are missing. During a build that can be many.
- **`cpu_percent` is the share of the whole machine.** 100 means that all processors are full. Task Manager counts like this too. Activity Monitor counts one core as 100%, so its numbers are higher. The value is the average between two reads, normally of 5 seconds, and in the first sample of about one.
- **`memory_bytes` need not add up to `memory_used`, in either direction.** Memory that processes share can count twice on a Mac, and on Windows not at all. A model that is mapped from its file counts little or not at all, although it fills the RAM.
- **The order can be off by a little.** A program keeps its line until another one uses at least one percentage point more, or a tenth more memory. Otherwise two programs that are about equal would change places all the time.
- **The list has its own age.** The agent reads the processes every 5 seconds and repeats the list until then. `window_start_unix_ms` and `observed_at_unix_ms` say which time it covers. If a read fails, takes more than 100 ms or could have a hole, the agent keeps the old list and tries again. After 10 seconds without a new one `programs` is `unavailable`, with the reason `read_failed` or `no_window`.

#### Programs on Apple Silicon

- **Programs of other accounts and of the system are missing,** such as the window server and the kernel. Without administrator rights macOS says nothing about them.
- **A part of an app has the name of the app.** Any other program has the name of its file.
- **The name can be only a version, such as `1.2.3`.** Some tools name their file after their version. In a place like `share/example-tool/versions/1.2.3`, also with `lib` or `opt` instead of `share`, the program still has the name of the tool, if the version has no letter. Otherwise only the version is shown, because the name of a folder could be private.
- **If an update has already deleted the file when the agent first sees the program,** only the name of the file is left, cut to 31 bytes. This is also true for a part of an app, which then has a line of its own.
- **`memory_bytes` is the physical footprint.** That includes memory that is compressed or moved to the disk, so a program can show more than it holds in RAM.

The source is `macos_libproc`. The agent uses `proc_listpids`, `proc_pid_rusage`, `proc_pidpath` and `proc_name`. They need no administrator rights and are in Apple’s public SDK, but **their header `libproc.h` says that it has private interfaces, which can change in future releases.** The path of a program is only used to find its name and is thrown away at once.

#### Programs on Windows

- **A program has the name of its file without `.exe`.** Upper and lower case make no difference. A few parts of Windows have digits behind `.exe`, and their name is shown as it is. The services of Windows are mostly in one line, `svchost`.
- **`memory_bytes` is the private working set,** as in the column **Memory (private working set)** on the **Details** page of Task Manager. The **Processes** page can show other numbers. The value has only what is in RAM, and nothing that other processes could share.
- **Compressed memory is left out.** Windows keeps the compressed memory of all programs in a process of its own, `Memory Compression`. It is no program, and Task Manager hides it too.

The source is `windows_process_list`. The agent gets all processes with one call, `NtQuerySystemInformation`, which needs no administrator rights. **[Microsoft says](https://learn.microsoft.com/en-us/windows/win32/api/winternl/nf-winternl-ntquerysysteminformation) that this function can change or be missing in future versions of Windows, that programs should use other functions, and that a change may not be noticeable.** The private working set, the CPU times and the time of the start are in fields that Microsoft only calls reserved. Their places are known from [System Informer](https://github.com/winsiderss/systeminformer/blob/master/phnt/include/ntexapi.h) and from [Geoff Chappell](https://www.geoffchappell.com/studies/windows/km/ntoskrnl/api/ex/sysinfo/process.htm).

**So the agent checks these fields at every read on its own process.** The start must be exactly the one that the documented function `GetProcessTimes` gives. The CPU time must lie between two calls of that function, one before the read and one after it. The private working set must be more than 0 and not more than the working set. If anything does not fit, there is no list, and after 10 seconds the reason is `read_failed`. The agent never guesses. The check shows that the fields are in the right place, but not that Windows itself counts right.

### Model servers in a snapshot

```sh
cargo run --locked -- agent --once --json --servers
```

What a paired agent sends has the field `servers`, and with `--servers` you see the same yourself: the model servers of this computer, and the models that they have loaded. **So far these are only Ollama on port 11434, LM Studio on port 1234 if it is installed for your account, and both on [the ports that you added](#model-servers-on-this-computer).** With `--servers` the agent looks once, before the first reading, and asks the same addresses as [`agent servers`](#model-servers-on-this-computer), with the same rare risk for [an Ollama up to version 0.32.3](#a-paired-agent-asks-by-itself). This works on macOS, Windows and Linux and needs no hub. **The name of a model can say what you work on, and it can contain an account name or the address of a private registry,** so keep the output private.

This example is invented:

```json
"servers": {
  "status": "measured",
  "list": [
    {
      "kind": "ollama",
      "port": 11434,
      "state": "up",
      "version": "0.41.0",
      "on_disk": 7,
      "observed_at_unix_ms": 1699999999000,
      "models": [
        { "name": "example-chat:8b", "memory_bytes": 6549825126, "context": 40960 },
        { "name": "example-small:3b", "context": 4096 }
      ]
    },
    {
      "kind": "lm_studio",
      "port": 1234,
      "state": "up",
      "on_disk": 3,
      "observed_at_unix_ms": 1699999998000,
      "models": [{ "name": "example/example-chat-8b", "context": 16384 }]
    },
    { "kind": "unknown", "port": 11500, "state": "no_answer", "is_added": true, "models": [] }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `kind`, `port` | Which server it is, and where it listens. `unknown` is a port that you added and on which no server has said who it is. |
| `state` | How it answers, see below |
| `is_added` | `true` if the port is on [your list](#model-servers-on-this-computer), also if it is a usual one. Missing if it is not |
| `version` | What the server says, 64 characters at most. Missing if it does not say it, as with LM Studio |
| `on_disk` | The number of models on the disk, without those that run in the cloud. Missing if the server did not say it |
| `observed_at_unix_ms` | When the server last said which models are loaded. With `--servers` that is a second or more before `taken_at_unix_ms`, and in what a paired agent sends normally up to 11 seconds. Missing if it has not said it yet |
| `models` | The models that were loaded at that time. `context` is the most tokens that fit in, not what is in use. `memory_bytes` is missing if this version of Ollama does not say it reliably, as with the `—` of `agent servers`, and always with LM Studio. |

| State | Meaning |
| --- | --- |
| `up` | The server said which models are loaded, at most 30 seconds ago |
| `loading` | That answer did not come within 2 seconds, but the server still says who it is. Most likely it is loading a model, or busy with one. After 5 minutes in a row the agent says `no_answer`. |
| `no_answer` | Nobody listens on the port, or the answer did not come or broke off |
| `bad_answer` | The server answered with an error, or in a way that this agent cannot read. On a port that you added it can also be another program. |

- **An empty `models` means "none is loaded" only with the state `up`.** With any other state nobody knows which models are loaded now. A paired agent then repeats those of the last answer, for two minutes at most.
- **An empty `list` means that no model server said who it is.** Nobody listens on the usual ports, other programs have them, or they did not answer or answered with an error. Without an installed LM Studio its port was not even asked. `agent servers` says which of these it is. A port that you added is in the list as soon as the agent has asked it.
- **A server that somebody closes** stays in what a paired agent sends for about 10 minutes, as `no_answer`. On a port that you added it stays for as long as the port is on your list.
- **What is missing is unknown, and not 0.**
- A list has at most 16 servers, and all of them together have at most 32 models. The rest is left out without a sign, so with 32 models in the list a server can have more loaded than it shows. A name has at most 128 bytes, and of a path it has only the last part.
- If a tunnel or a container brings the server of another computer to one of these ports, its models are in the list too, as are those that LM Studio lists with LM Link, and nothing in the snapshot says so.
- With `--servers`, each port that hangs delays the output, normally by about 2 seconds and by about twelve at most. It does not change the readings.
- Later versions can add kinds, states and fields. A state that you do not know means that the server is there.

**What a paired agent sends can have a reason instead of the list,** without a time beside it: `{ "status": "unavailable", "reason": "not_yet" }`. The messages of the first seconds after each start say `not_yet`, and `switched_off` means that [`agent.no-servers`](#send-no-names-of-models) is there. With `read_failed` the part of the agent that asks has stopped because of a fault. The other readings go on, the log has a line with `panic`, and only a new start of the agent helps. In a pause the field is missing, and also in what an older agent sends.

**The hub gives the newest list of each machine [as JSON](#read-the-newest-state) to every paired browser,** and never stores it. [The page](#the-page) and [the terminal](#watch-live) show it. A series with `--count` cannot have model servers yet.

## Verify the build

The [CI workflow](.github/workflows/ci.yml) builds and tests on macOS, Windows and Linux. At the [initial M1 merge](https://github.com/AaronCx/t3th3r/pull/1), [all three native jobs and the blocked-source check passed](https://github.com/AaronCx/t3th3r/actions/runs/50682419380). With physical adapter checks enabled, the [Windows capacity build](https://github.com/AaronCx/t3th3r/actions/runs/50709293185) passed native tests and reported GPU utilization, dedicated use and capacity as unavailable on the hosted runner. The [GPU residency build](https://github.com/AaronCx/t3th3r/actions/runs/50716916987) passed its native checks with residency unavailable on the hosted Mac. The [GPU power build](https://github.com/AaronCx/t3th3r/actions/runs/50719443235) also passed, with GPU power unavailable on the hosted Mac. Counter availability varies by hardware, driver and permissions.

For local verification, use a C compiler, Python 3.12 or later and Node.js 22.18 or later with npm. The full sequence below uses a POSIX shell. Build once to populate the Rust dependency cache before using `--offline`. `npm ci` installs the locked packages with lifecycle scripts disabled. The browser tests need their own copies of two browsers, about 500 MB. After `npm ci`, get them once with `npm exec --prefix web -- playwright install --only-shell chromium webkit`.

```sh
npm ci --prefix scripts --ignore-scripts --no-audit --no-fund
npm ci --prefix web --ignore-scripts --no-audit --no-fund
npm run build --prefix web
npm test --prefix web
npm run check --prefix web
cargo fmt --all -- --check
cargo build --offline --locked --workspace -j 1
npm run browser --prefix web
cargo clippy --offline --locked --workspace --all-targets -j 1 -- -D warnings
cargo test --offline --locked --workspace -j 1 -- --test-threads=1
python3 -B -m unittest discover -s scripts
python3 -B scripts/check_blocked_sources.py
python3 -B scripts/check_npm_licenses.py
node scripts/check_snapshot_schema.cjs
```

The Python tests cover the observer and offline comparison tools using synthetic captures, the check of the background agent using invented logs, and the check of a run of 24 hours using invented databases. The blocked-source check reads every file Git tracks, and every new file it does not ignore, and looks for known private-backend, stored-credential, browser-session and terminal-scraping references. It leaves out only itself and its own test. The schema check validates a native snapshot (in CI with `--servers`), six example snapshots and the synthetic captures, and it makes sure that the schema refuses broken ones. It also checks the example answers of the hub against [docs/openapi.json](docs/openapi.json). It runs the debug binary, so build first. On the hosted Mac it also requires measured CPU usage, physical RAM and swap, and a reading for RAM used. Windows CI also checks the declarations of Windows calls against the installed x64 Windows SDK, runs WDDM enumeration, checks the reason on a PC without energy meters, compares [the list of programs](#programs-on-windows) with documented calls and [checks live PDH timestamps](docs/m1-accuracy.md#windows-pdh-timestamps) against the CLI process lifetime. That timing test requires measured CPU usage and checks GPU readings when available. Enumeration can succeed without exposing an eligible GPU.

**The source of the hub’s page is in `web/`,** built with Svelte. `npm run build` writes `page.html`, `page.js`, `page.css` and `scheme.js` into `crates/hub/src/server`, and `web/src/api.d.ts` from [docs/openapi.json](docs/openapi.json). These files are in Git, so `cargo build` needs no Node. After a change in `web/` or in `docs/openapi.json`, build the page first, because the tests and the hub use these files, and commit them too. CI builds them again on all three systems and compares them. The browser tests try the page in WebKit, also in the size of a phone, and in Chromium. On Windows, CI tries its layout in the installed Edge. A small server gives most of them invented answers. The others start a real hub of this build, so run `cargo build` before them. On Linux they are skipped, because there is no hub yet. Each of these hubs has a home folder of its own, listens only on `127.0.0.1` with a random port, and gets the readings of two invented machines. No test needs a network. In CI these tests run on macOS. `node tests/picture.ts` in `web/` takes [the picture of the page](#t3th3r) and [the one of the themes](#color-themes) again from invented readings. Run it after a change of the look.

On macOS and Windows, CI also installs the real background agent, replaces it, kills it, waits for its return and removes it. On the Mac it also installs the hub, opens its page, checks that it listens only on `127.0.0.1`, and removes it. This test is ignored by default. Another test runs a real hub and a real agent on the same computer and kills the hub in the middle of requests. Afterwards no sample may be missing in the database or count twice. In CI on macOS and Windows, a real agent also asks an invented model server, and no file may have the name of its model afterwards. On Windows, CI checks that the program asks for no console window and that `agent install` refuses an administrator.

A Rust test compares `docs/openapi.json` with the code. After a change of the interface, this writes the file anew:

```sh
UPDATE_OPENAPI=1 cargo test --offline --locked -p t3th3r-hub --lib openapi
```

**The page and the terminal say the same,** but one is TypeScript and the other is Rust. `crates/proto/tests/fixtures/shown.json` has the cases, and a test of each side reads them. If you change such a text or number, change both sides and this file. The files `watch-*.txt` in `crates/agent/tests/fixtures` have whole screens of `watch`. After a change on purpose, the failing test prints the new ones.

CI also checks the license and the source of every Rust dependency against [deny.toml](deny.toml), and `check_npm_licenses.py` does the same for every npm package in the lock files. It also compares the licenses there with those of the installed packages. Those are only tools for the build and the tests. The page itself has code of two of them, Svelte and its helper `esm-env`. Both have the MIT license, and `page.js` begins with the two texts.

## M1 accuracy

The checker wants every reading to be **within 5% of the corresponding UI reading, plus half of the last digit the UI shows,** on both macOS and Windows. The average difference in each scenario must also be within 5% or half of that digit, whichever is larger. For Windows RAM used and GPU memory a whole digit counts instead of half, because two rounded numbers can be behind one reading. The report shows the average with its sign. The [M1 accuracy procedure](docs/m1-accuracy.md) covers the one-terminal observer, aligned idle and steady samples, equivalent UI definitions and offline replay. Synthetic fixtures, CI and resource checks cannot establish physical accuracy.

**Result in December 2026: the averages were within the limit in all five recordings. The owner accepted them as the M1 gate on 2026-12-21, so M1 is finished.** The checker’s stricter rule for every single reading was not met. The checker stays as it is for later checks. On both systems a script read the numbers from the UI while the agent ran. This was not a run of the checker described below. The table shows the average difference, agent minus UI, over the same moments. For Windows it assumes that Task Manager shows a number half a second late. The averages are within the limit for any delay from 0 to 1 second.

| Reading | Mac with M1, quiet | Mac with M1, busy | Windows PC, quiet (earlier build) | Windows PC, half busy | Windows PC, busy |
| --- | --- | --- | --- | --- | --- |
| CPU usage, points | +0.5 | -0.1 | -0.5 | -0.6 | -0.3 |
| RAM used | under 0.1% | under 0.1% | -0.2% | +0.1% | +0.1% |
| Swap used | +0.1% | +0.1% | not shown | not shown | not shown |
| GPU usage, points | not shown | not shown | 0.0 | +0.3 | +0.5 |
| GPU memory used | not shown | not shown | -1.4% | +0.4% | -0.3% |

The quiet Windows recording is from a build before the last changes. CPU and RAM are calculated the same way today. The GPU calculation is new, and the GPU was nearly idle in the half busy recording. The CPU difference in the quiet recording is close to the limit of 0.6 points. Windows’ own processor counter was also lower than Task Manager there.

Physical RAM agreed on both systems, and logical processors and uptime agreed on Windows. For GPU memory capacity the agent reads 1.9% less than the sum of what Task Manager shows. The likely reason is memory that the hardware reserves.

- **Single CPU and GPU readings can be further apart than 5%,** most of all on a quiet machine. On Windows 89 of 125 single CPU readings were within the limit: 13 of 45 quiet, 36 of 40 half busy and 40 of 40 busy. These counts use the delay that fits each recording best. The programs do not measure the same second. Windows’ own processor counter did about as well against Task Manager, with 82 of 120 within the limit. On the Mac 2 of 9 quiet and 9 of 9 busy CPU readings were within the limit. A second monitor that ran at the same time also missed often on the quiet Mac, with 4 of 8. For the GPU there was no second source.
- **Windows’ GPU counters can fail for a moment.** This happened once in 140 samples of the current build. Task Manager showed 0% while the card was fully busy, and the agent reported `unavailable`.
- **Watts and fan speed are not part of this check.** Activity Monitor and Task Manager do not show them.

This is a small sample: one Mac and one PC. To repeat the check by hand, build the agent and use the matching `scripts/capture_m1_accuracy.py` in a private terminal. On Windows, starting a new process at a Task Manager refresh can use up the entire 250 ms alignment allowance. For **CPU and GPU** the helper now prepares a separate `--once` process and its counters first. Wait for **Ready**, then press Enter at one visible refresh and again at the next. The first mark triggers real collection. Both ends of the measured window must still align within 250 ms. Windows CI [checks the timing path](docs/m1-accuracy.md#windows-observer-timing) using independent clock marks. GPU coverage requires working hardware counters.

The Windows Memory and temperature checks and all macOS panes still launch at the first mark. After the second mark, reading the response and waiting for exit share a five-second budget. A response timeout or more than 64 KiB of JSON makes the attempt invalid. The observer keeps readings in memory by default. Its comparison file uses format v4, with the names of snapshot format 2. On a PC with several GPUs you still enter the combined numbers from Task Manager. The observer adds up the memory of all GPUs in the snapshot and takes the highest usage and temperature.

On Windows, run `py -3.12 -B scripts/capture_m1_accuracy.py --gpu-temperature` separately when Task Manager shows comparable temperatures for the full GPU set. This in-memory check takes three idle and three steady observations. The v4 comparison covers the other UI readings. It cannot certify GPU temperature. Neither Activity Monitor nor Task Manager provides a confirmed equivalent for the corresponding fan reading.

## What’s next

M1, the agent for one machine, is finished, and M2, a hub with one dashboard for several machines, has passed [its check of 24 hours](#check-a-run-of-24-hours). The agent can already run in the background. It prints snapshot format 2 and can send it to a hub. The types of that format are in `crates/proto`. What the agent asks model servers is in `crates/adapters`. The hub is in `crates/hub`. It can pair machines, store what they send, and give the newest readings, the programs that use the most, the model servers, alerts, the energy of today, the price of electricity and the history to a paired browser as JSON. It can also store and give [the tokens of each day](#read-the-tokens-of-each-day), but nothing sends them yet. Its page shows the newest readings of each machine, their last 5 minutes as a graph, the model servers with their loaded models, the sums with their cost, the alerts, the programs that use the most, and where each reading comes from and how old it is. A terminal shows the state [in one line](#in-the-terminal), also [in tmux and Claude Code](#in-tmux-and-claude-code), and [all machines live](#watch-live) with the same graphs and programs, and with the loaded models of each machine.

Linux collectors, adapters for llama.cpp, vLLM and oMLX, and the speed of model servers follow. Other planned work includes optional local inference routing, vendor API spending and estimates of the electricity cost per million tokens where measured power and throughput are available. The standalone agent has no provider or account integration. Planned subscription readings would use documented Claude Code and Codex interfaces. A versioned API for optional consumers is planned for M5.

## Prior art

[macmon](https://github.com/vladkens/macmon) demonstrates Apple Silicon telemetry. [Ollama Herd](https://github.com/geeks-accelerator/ollama-herd) explores fleet management for local inference. [exo](https://github.com/exo-explore/exo) explores distributed inference across devices.
