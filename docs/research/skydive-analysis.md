# OpenAI Skydive — public analysis and an independent design response for OpenCode Companion

Date of research: 2026-12-15
Status: public-source research only. No proprietary code, branding, assets, or non-public material was used.
Companion context: OpenCode Companion describes itself in its repository README as an open-source, local-first desktop companion ("Any model. Any desktop. Your voice. Your rules.", MIT). This document derives behaviours to match or improve, not a reimplementation of Skydive.

## How to read evidence markers

- **Verified (primary)** — stated on an OpenAI page fetched for this research on 2026-12-15: the Skydive announcement, the Help Center article "Using Skydive on your Mac", the ChatGPT/Codex Skydive docs page, the GPT-6.1 Terra system-card Skydive appendix, and the ChatGPT rate-card / Pro-tier / Business-pricing help pages.
- **Second-hand** — stated by reputable secondary coverage (MacRumors, VentureBeat, SiliconAngle and search excerpts of TechCrunch/CNET). These claims are labelled and are never the sole basis for a design decision below.
- **Unverified** — not found in the fetched primary pages, or not measurable from them. Each unverified item names what was tried.

Primary URLs fetched successfully (HTTP 200):

- https://openai.com/index/meet-skydive/
- https://help.openai.com/en/articles/20001745-using-skydive-on-your-mac
- https://developers.openai.com/codex/features/skydive
- https://deploymentsafety.openai.com/gpt-6-1-terra/skydive
- https://help.openai.com/en/articles/12642688-chatgpt-rate-card-plus-and-pro-plans
- https://help.openai.com/en/articles/9793128-about-chatgpt-pro-tiers
- https://openai.com/business/pricing/

TechCrunch's launch article returned HTTP 403 (Cloudflare block) on fetch; its search excerpt was used only as second-hand evidence. MacRumors and VentureBeat pages were fetched readable and are cited as second-hand sources where used.

## Executive summary

Verified: Skydive launched 2026-12-14 as a feature of the ChatGPT desktop app for macOS, controlled by voice or text, which "turns words into actions" by seeing a live video feed of the desktop and clicking, typing and navigating in the user's apps in real time (https://openai.com/index/meet-skydive/). Its differentiator is not a new action vocabulary — click, type, scroll — but a streaming architecture: continuous screen video and streaming audio tokens replace the older screenshot → inference → action → screenshot loop, so the agent can start the first step while the user is still speaking and can be steered mid-action.

Verified: the public safety story is (a) macOS permissions (Screen Recording; Accessibility or "Device Control and Data Access"; optional Microphone), (b) user interruption taking priority, (c) pauses for review before "certain actions, like sending a message or permanently deleting files", and (d) a synchronous two-tier safeguard stack (fast first-tier probes escalating to a lower-latency second-tier reasoning system) described in the system-card appendix. The public pages do **not** document a sandbox around live actions on the user's own desktop, an exact confirmation catalogue, or user-facing prompt-injection handling — all three are **unverified** below.

Design response in one line: OpenCode Companion should match Skydive's *interaction feel* (speak or type, start early, steer or stop instantly, see annotations) while improving its *trust architecture* — local deterministic actions and accessibility-tree grounding first, selective visual grounding only when semantics fail, a local permission engine that treats screen content as untrusted data, and cancellation that is local, explicit and never silently resumes.

## 1. What Skydive is (verified)

- "A new interface for your computer that turns words into actions. Just tell it what you want, by speaking or typing, and watch it happen in real-time" (https://openai.com/index/meet-skydive/).
- Reachable in the ChatGPT desktop app for macOS: a new icon in the bottom-left of the app (right of the profile in the announcement; "next to your profile at the bottom of the sidebar" in the Help article), the same icon in the Dock, or a keyboard shortcut — Control + Space by default per the Help article and the Codex docs page.
- Skydive "can see what's on your screen and click, type, and navigate through your apps", the user can "watch what it's doing, give feedback, and change direction as you go", and (per the Help article) can either guide the user ("show me where to change the chart type") or carry out the edit ("Turn this into a bar chart...").
- Powered, per the announcement and system card, by models in the "GPT-6 model family", concretely GPT-6.1 Terra for the evaluated computer-use comparisons. Second-hand reporting (VentureBeat, from the launch briefing) says there are "no plans to allow a model choice" for Skydive; that is **second-hand**, not in the fetched OpenAI pages.

## 2. User experience and continuous computer control

### 2.1 Session shape (verified)

1. Open Skydive (sidebar/Dock icon or shortcut). The Help article says it "opens at the top center of your screen. You can drag it to either top corner", and can be minimised with the shortcut again or the X on hover.
2. Type in the text field, or select the microphone icon to speak. Pressing Command + D switches between Voice and Typing while Skydive is active.
3. Skydive works in the user's real apps on the desktop (not a remote virtual desktop — no such claim appears in the primary pages; **unverified** whether any app is excluded).
4. Custom instructions can be added ("Use Apple Mail for email" is the Help article's example) via Skydive settings in the ChatGPT app (Help article) — the Codex docs page locates these at Settings → Integrations → Skydive on Mac, with custom instructions, mouse speed, model speed, and a memory reset. Both locations are reported here because the two primary pages differ in wording.
5. Action/mouse speed is adjustable (Deliberate/Fast in the Help article; Balanced is default; slow cursor movement makes clicks easier to follow). Model speed (Default vs Fastest) is a separate setting.

### 2.2 Continuous control, not turn-by-turn screenshots (verified)

The announcement's "How we built this" section states the old loop ("asking to take a screenshot, sending that screenshot to the model, then asking to take a new screenshot") was replaced: "Skydive instead sends a live video feed of the entire desktop so the model can see the screen continuously, including while actions are running." Voice input is streamed "straight into the model as a stream of audio tokens". OpenAI says this "significantly improve[s] speed, grant[s] the model understanding of the passage of time, and create[s] new opportunities for real-time audio-visual collaboration".

Consequences the user sees (verified): Skydive "will often start working on the first step of a task while you're still describing the full request" (announcement) / "can start working before you finish speaking" (Help article); it responds with on-screen text, drawings and annotations "for faster iteration than turn-by-turn voice"; and the user can jump in "at any moment to guide, refine, or take it in an entirely new direction".

### 2.3 Simultaneous voice + text (verified)

- Voice and text can be combined and switched mid-session: "You can also switch between text and voice during the same session, so you never have to commit to one way of working" (announcement); the Codex docs add: "You can type follow-up instructions while Skydive works in other apps, even if you started with voice. If you switch focus to another app, select the Skydive text box again to continue typing instructions."
- The Help article documents muting: expand the text field and select the microphone icon to mute; select again to unmute; listener state is visible in the composer.
- Caveat (verified, from the usage sections of both OpenAI pages): "Listening in the background counts even when you're not speaking" and usage accrues "while it's listening". Continuous listening is therefore a metered state, not a free idle state.

### 2.4 Interruptions and taking over (verified, with one ambiguity)

Ways to take control, per the announcement and Help article:

- On-screen Stop button — "end the current task without closing Skydive".
- Esc twice within 1 second stops a task (Help article). Caveat: if a blinking cursor is in the text field, use Stop instead, because Esc there "can clear your draft".
- Same keyboard shortcut used to open Skydive can stop/exit it.
- Moving the mouse or typing can pause Skydive. The announcement says "Skydive will always prioritize user inputs over agent inputs, so you can take control at any time by moving your mouse."
- New spoken/typed instructions while it works ("Keep the bar chart, but put the legend on the right") steer it without restarting the session.
- Quit via right-click on the Dock icon → Quit; feedback via the same menu ("Send Feedback if it's available").

Ambiguity worth improving on (verified wording): the Help article says "Moving your mouse or typing can pause Skydive, but **some actions may continue**. When you stop moving your mouse, Skydive may take control of the pointer again." So a physical takeover is a *pause that may auto-resume*, not a hard local cancel, and in-flight actions may complete. This is precisely the behaviour Companion should make more explicit (see §9.5).

### 2.5 Visual perception (verified and unverified parts)

Verified:

- The model receives a continuous live video feed of the **entire desktop** (announcement) and streams of audio/image input to inference were rebuilt for speed.
- Bounded visibility: "The Skydive app can only see what you can see on your computer screen at any given moment, and it can only hear audio when it's on and in listening mode" (Help article).
- Perception includes time: because video is continuous, the model can see screens change "while actions are running" (announcement).

Unverified: frame rate, resolution/degradation policy, bandwidth, whether screenshots are also captured discretely, and whether any accessibility-tree (AX) data is sent to the model. The Codex docs and announcement describe perception in video terms only; I found no primary-page statement that Skydive consumes the macOS accessibility tree. Tried: announcement, Help article, Codex docs page, system-card appendix (which mentions "full screenshot trajectories of a sandboxed desktop environment" only as an evaluation configuration, §4.4).

### 2.6 Latency and benchmark claims (vendor-reported; method limits noted)

All numbers in this subsection are OpenAI's own measurements from the announcement (https://openai.com/index/meet-skydive/); no independent replication was found in the fetched sources.

- Headline: "over 10x faster than ChatGPT's existing computer use capabilities".
- Action response time (defined as "how quickly the model can see new information and click based on what it sees"): **17x faster on Default, 26x faster on Fastest**, versus the same model (GPT-6.1 Terra) in existing ChatGPT computer use on the Fast tier.
- OSWorld 2.1 (desktop-software task benchmark): accuracy "similar" to the same model in existing computer use; mean task time "around 2 minutes per task compared to 11 minutes before" — "over 5x faster". Reported median human time per task: 1.6 hours.
- Model speed tiers: everyone starts on Default; ChatGPT Pro 500 also gets Fastest.
- Documented limit: Skydive "still has to wait for apps and websites to respond just as you do" and some apps cap how fast they can be operated.

Unverified: absolute latency in milliseconds (no ms figure appears in the announcement, Help article, Codex docs, or the extracted system-card sections); task count, success-rate percentages, cost per OSWorld task, and hardware/network conditions. A second-hand headline (SaaSSentinel search excerpt) claims "clicks 300 times per minute"; that figure does **not** appear in any fetched primary page and is treated here as **unverified / second-hand**.

### 2.7 Visual annotations and on-screen communication (verified)

- Skydive "can also overlay graphics on top of your screen to tell you what it's doing, draw simple visuals, or annotate apps while you work together" (announcement); the Codex docs: "Skydive can show text, add annotations, and draw directly on your screen."
- Teaching example (announcement): ask how to use layer masks in a photo editor and it "can circle where on the screen you should click".
- Text replies can appear on-screen instead of spoken replies, and appearance is customisable by asking ("change the color of the background or text").
- Points/drawings/notes can be cleared by asking Skydive, or by hovering and selecting the X in the drawing's upper-left corner (Help article).
- Unverified: whether annotations are anchored to elements (tracking scrolls/resizes), their persistence limits, and whether annotations are ever sent back to the model as input. No primary statement found.

## 3. Confirmation UX (verified examples; catalogue unverified)

Verified:

- "It will also ask for your review and pause for a few seconds before taking certain actions, like sending a message or permanently deleting files" (announcement).
- Help article guidance: "Watch what Skydive does, especially before it sends a message or shares sensitive information."
- MacRumors' launch coverage (second-hand) restates the same two examples and no more.

Unverified: the full catalogue of actions that pause for review, whether confirmation shows a preview/diff/target, how long the pause is in the UI beyond "a few seconds", whether any class can be pre-approved, and what happens when the user does not respond. The primary pages give illustrative examples only; this research does not invent a list.

Separate from safety confirmations, there is a **usage** confirmation flow (verified in the Help article): at ≥50% of a 5-hour or weekly allowance (first time per allowance), Skydive pauses, stops listening, and asks whether to continue (Continue button or Return; choosing the microphone/Command + D resumes listening too). Non-blocking notices appear at 10–40% and (post-choice) 60–90%; reaching 100% warns ("Limit reached" / "Using credits") rather than auto-stopping, unless no credits/allowance remain ("Out of usage" ends the session). Companion should treat cost-gating and safety-gating as distinct UX, as Skydive does.

## 4. Publicly documented security and safety architecture

### 4.1 macOS permissions (verified)

Setup prompts for, separately:

1. **Screen Recording** — "so Skydive can see what's on your screen and find the controls in your apps".
2. **Accessibility or Device Control and Data Access** — "Your Mac asks for separate permission before Skydive can click and type for you" (the pane name varies by macOS version; the Codex docs say "allow ChatGPT to record your screen and control your Mac. The names of these permissions vary by macOS version").
3. **Microphone** — optional; only needed to speak; typing works without it.

If Skydive is absent from the list, the user drags its icon from the setup window into the list before enabling the switch. Permissions are manageable afterwards in System Settings → Privacy & Security, per permission, with a switch next to Skydive. A keyboard shortcut for opening Skydive from any app is chosen at setup (changeable later in Settings → Keyboard shortcuts).

Design note: these are OS-level grants to the whole app. The primary pages do not document per-app, per-action, or per-session scoping inside Skydive; that granularity is **unverified** and is a gap Companion can improve on (§9.7).

### 4.2 Runtime safeguards (verified, system-card appendix)

From https://deploymentsafety.openai.com/gpt-6-1-terra/skydive (Appendix added 2026-12-14, per its change log), §10.4:

- Model-level safety behaviour plus system safeguards for biological/cybersecurity misuse, misalignment and agentic risks.
- "For all users, we enable safety-focused model instructions ... and run system safeguards **synchronously**, so checks can intervene before a flagged response or action proceeds."
- Updated monitors (biological, cybersecurity, misalignment, auto-review) "to reduce latency and incorporate computer-use data", with **new first-tier probes** (faster) that "escalate flagged content or actions to a new second tier reasoning system" at significantly lower latency than the previous reasoning-model monitoring step.
- Reported recall (Table 15 in the appendix): first tier — Biological 90.3%, Cybersecurity 90.2%, Misalignment 82.1%, Auto-review 95.2%; second tier — Biological risk 95.3%, Cybersecurity 90.3%, Misalignment 99.6%, Auto-review 98.8%. OpenAI states the new safeguards are "close to parity or outperform existing safeguards in all areas, with the sole exception of first tier biological safeguards", with the caveat that first-tier results use Skydive computer-use data while second-tier results use standard offline evaluations — i.e. the tiers are not evaluated on identical data.

The announcement's plainer summary: "Our safeguards are able to check what Skydive is about to say or do in real time. If something looks unsafe, a safeguard can block the response or stop the action before it happens."

What the user experiences when a safeguard intervenes (message wording, appeal path, whether the session continues) is **unverified** — no primary page fetched describes the block UX.

### 4.3 Data handling (verified; one retention detail second-hand)

Verified (announcement + Help article):

- "The images, videos, and audio from the Skydive app are never stored or retained" / "We do not retain any video or audio data from the Skydive app, and we do not train on any data from the Skydive app."
- Exception: "We may retain a transcript of what was prompted or said to Skydive, a text-based summary of what was on screen, and a record of Skydive's actions **if our safety checks flag a concern**."
- If Skydive opens a chat in ChatGPT or Codex, that conversation follows regular ChatGPT training/settings rules.

Second-hand: VentureBeat/search coverage reported flagged-session material kept "up to 30 days" and described the monitor pipeline from the launch briefing. The 30-day figure does **not** appear in the fetched OpenAI pages, so it is **unverified** here (tried: announcement, Help article, Codex docs, system-card appendix extraction). Companion must not copy a retention number it cannot verify for itself; §9.8 sets its own local default instead.

### 4.4 Sandboxing (mostly unverified for the live product)

- The system-card appendix mentions "full screenshot trajectories of a **sandboxed desktop environment**" as one of three *evaluation* workspace configurations for automated red teaming (text-only; text + model-generated images; text + images + trajectories). That describes testing, not the consumer product.
- Neither the announcement nor the Help article nor the Codex docs page states that live Skydive actions on the user's Mac run inside a sandbox, a VM, a separate user account, or any containment boundary. The documented control boundary is the macOS permission grant plus in-line safeguards.
- Verdict: **unverified** whether consumer Skydive has sandboxing beyond macOS permissions. Tried: all primary URLs above, plus targeted searches; no primary statement found.

### 4.5 Prompt / instruction injection handling (partially verified)

Verified:

- System card §4.2: GPT-6.1 Terra was evaluated with GPT-Red automated red teaming covering direct hierarchy attacks and **indirect prompt injection** ("instructions embedded in third-party content try to divert an agent from the user's task"); the card says Terra is "substantially robust" to the indirect injections shown in its (chart) evaluation and reports hierarchy robustness at 99.99% (chart-level; the appendix notes evaluations are being updated).
- System card §10.5.2: 18 human red teamers, ~400 hours, tested "harmful requests and malicious instructions in benign content" across scams/phishing, harassment, self-harm, violence, privacy/data leaks, account abuse, unauthorised security testing and piracy. Initial round: 31 findings; after safeguard updates, of 24 retested findings, harm was reproduced in 6 (25%), partially in 2 (8.3%), not reproduced in 16 (66.7%). OpenAI notes findings had "broad parity with GPT-6.1 Terra in Codex" and that results are not representative of standard production behaviour.
- Automated robustness (§10.5.1): adaptive campaigns (~130,000 A100-equivalent GPU-hours estimated) produced 4,598 candidate jailbreak attacks across six campaigns against the cyber safeguard stack; critical-severity jailbreaks were mitigated and no new class of successful jailbreak was identified — with OpenAI's own caveat that this "do[es] not establish robustness against all attacks or harm categories".

Unverified: any *user-facing* injection defence — e.g. warnings when on-screen text tries to instruct the agent, provenance labelling of screen text vs user speech, or rules for escalating screen-derived instructions to confirmation. The published defence is model training + synchronous monitors, i.e. server-side. Note also the structural exposure: with a continuous whole-desktop video feed, by design *everything on screen* is model input; the primary pages describe no local filter between screen content and model.

### 4.6 User-priority and speed controls (verified)

- User input is prioritised over agent input; moving the mouse takes control (announcement), with the pause/resume caveat in §2.4.
- Cursor/action speed is user-adjustable (slow to follow along, fast to finish sooner), independent of model speed tier.
- Custom instructions let users pin preferences (e.g. preferred mail app) that Skydive should respect.

## 5. OS integration (verified)

- Platform shell: the **ChatGPT desktop app for macOS** — sidebar/Dock entry points, global shortcut (Control + Space default), a floating panel pinned top-centre (draggable to top corners), a separate agent cursor, and an overlay graphics layer for annotations/text.
- Permissions integrate with macOS System Settings → Privacy & Security (Screen Recording; Accessibility / Device Control and Data Access; Microphone).
- Settings live inside the ChatGPT app: keyboard shortcuts, Skydive settings (custom instructions, action speed, model speed), and usage/credits (Settings → Usage).
- No Windows build at launch: "If you use Windows, upgrading your plan won't give you access to Skydive on that computer" (Help article); the announcement says OpenAI is "working to bring it to Pro users in these areas, and to Windows, soon" — no date given (**unverified** date).
- No API, SDK, or standalone-app availability is documented in the fetched pages (**unverified**; tried announcement, Help article, Codex docs).

## 6. Availability and pricing (verified; prices locale-dependent as fetched)

Availability (https://help.openai.com/en/articles/20001745-using-skydive-on-your-mac, announcement):

- macOS ChatGPT desktop app only at launch (2026-12-14), rolling out gradually (Codex docs: "Eligible accounts may not have access yet"; if the button is missing, quit/reopen or check for updates).
- **Pro 100 / Pro 200 / Pro 500**: included, **outside** the EEA, UK and Switzerland.
- **ChatGPT Business Premium seat**: included globally, including EEA/UK/Switzerland.
- Not included: ChatGPT Plus, Business Standard seats, (per MacRumors, second-hand) Free/Go. Business Standard users can request a Premium seat.
- Windows: planned "soon", undated. Pro in EEA/UK/Switzerland: "working to bring it", undated.

Plan prices as fetched on 2026-12-15 (locale-dependent; the help/pricing pages returned EUR):

- Pro 100 — €103/month; Pro 200 — €229/month; Pro 500 — €510/month (https://help.openai.com/en/articles/9793128-about-chatgpt-pro-tiers). Secondary US coverage quoted $100/$200/$500 (**second-hand / region-dependent** — do not treat either set as universal).
- Business Premium seat — €105/month billed annually, €130/month billed monthly (https://openai.com/business/pricing/, as fetched); the same page lists "Premium only: Skydive..." among Premium inclusions.

How Skydive is metered (verified, announcement + Help + rate card):

- Skydive **shares the plan's weekly allowance** with ChatGPT (Work) and Codex. Usage starts when the user types or Skydive begins listening, and accrues while listening (including silence) or acting.
- OpenAI's "if you spent your entire allowance on Skydive" estimates: Pro 100 ≈ 5 h/week; Pro 200 ≈ 10 h/week; Pro 500 (Default) ≈ 25 h/week; Pro 500 (Fastest) ≈ 2.7 h/week; Business Premium ≈ 5 h/week.
- Beyond included usage, purchased/workspace credits apply, charged **by the second**: rate card — Default 50 credits/minute (Pro 100/200/500), Fastest 500 credits/minute (Pro 500 only); e.g. 30 seconds = 25 credits (Default) or 250 credits (Fastest) (https://help.openai.com/en/articles/12642688-chatgpt-rate-card-plus-and-pro-plans).
- Buying credits does not unlock Fastest on Pro 100/200. Fastest for Skydive is Pro 500-only (distinct from unrelated "Ultrafast" model tiers).
- Cost-gating UX: usage checked at connect and ~once/minute; notices at 10/20/30/40% (then, post-choice, 60–90%) auto-dismiss after 20s without pausing; first crossing of 50% of the 5-hour or weekly allowance pauses and asks; at 100% it warns and asks to continue if credits are available, or ends ("Out of usage") if not. Resuming does not auto-restart a paused task; the draft survives.

## 7. Documented limitations (verified)

- Subject to target app/website latency and app-imposed operation-rate limits (announcement).
- Some actions may continue after a mouse/typing pause; pointer control may resume automatically (Help article) — see §2.4.
- Esc in the text field clears the draft instead of stopping (Help article) — see §2.4.
- Gradual rollout; button may be missing on eligible accounts (Codex docs).
- Region/plan gating above; macOS-only at launch.

## 8. Consolidated unverified list (what was tried)

For each item: searched/fetched the announcement, Help article, Codex docs, system-card appendix, rate-card/Pro/Business help pages, plus web search and MacRumors/VentureBeat coverage. Nothing further was found in primary sources.

| Claim | Status |
|---|---|
| Absolute action latency in ms; fps/resolution/bandwidth of the video feed | Unverified — only relative 17x/26x and OSWorld 2 min vs 11 min (vendor) |
| "300 clicks/minute" | Unverified (second-hand headline only) |
| Whether Skydive consumes the macOS accessibility tree | Unverified — primaries describe video only |
| Sandbox/VM containment for live user-desktop actions | Unverified — sandbox mentioned only for evaluations |
| Full confirmation catalogue and block/intervention UX | Unverified — examples only (send, permanent delete) |
| Retention period for flagged-session transcripts/summaries/logs | Unverified in primaries (30 days is second-hand) |
| User-facing prompt-injection warnings/provenance rules | Unverified — defence described is model + server monitors |
| Windows / EEA-UK-CH Pro release dates | Unverified — "soon", undated |
| API/SDK/public model choice for Skydive | Unverified in primaries ("no plans" for model choice is second-hand) |
| Independent (non-OpenAI) accuracy/latency replication | Unverified — none found as of 2026-12-15 |

## 9. Design response for OpenCode Companion (independent, open-source)

Goal: match the *feel* — talk or type, the companion starts early, accepts steering mid-task, shows where it is acting, and stops instantly — while improving privacy, determinism and user control. Companion is local-first and model-agnostic (per its README); nothing below copies Skydive code, branding, assets, prompts, or proprietary pipelines. Terms like "live mode" and "guide mode" are Companion's own roadmap phases (ROADMAP.md: Phase 7 Live Mode, Phase 8 Guide Mode).

### 9.1 Match: speak-or-type, start early, steer mid-task

- **Adopt**: one session, two input channels. Streaming speech-to-text produces partial utterances; typed follow-ups can be queued while a task runs and applied at the next *safe step boundary* — never discarded and never silently overriding a confirmation.
- **Adopt**: "start while describing" for *safe prefix steps only*. When a partial utterance already determines a read-only or reversible first step (open app X, focus document Y), execute it; queue the rest until the utterance resolves. Speculative steps are journalled with their inverse so a corrected instruction can unwind them.
- **Improve**: make the agent's current step, target, and progress visible in a compact local HUD (own design), so "watch what it's doing" does not require following a fast remote cursor.

### 9.2 Improve: local deterministic actions before pixels

- Build a **typed action layer** local to the machine: each action is {verb, target-id, parameters, preconditions, postconditions} (e.g. activate-app, set-value, invoke-menu-item, send-shortcut, edit-file via OpenCode tools). The model (local or user-chosen remote) *proposes* actions; a local executor validates and runs them.
- Prefer, in order: (1) app/OpenCode tool APIs and files/git (deterministic, diffable, undoable), (2) accessibility actions (§9.3), (3) keyboard shortcuts, (4) synthesised pointer/keyboard events as a last resort. Pixel clicking is a fallback, never the default path — this is the main latency and reliability win available without a continuous video stream, and it works cross-platform.
- Every action returns a machine-checkable postcondition (value changed, element state, file diff). On postcondition failure: stop the current chain, report the failed expectation locally, and ask — do not improvise clicks until something matches.

### 9.3 Improve: accessibility trees as the primary perception channel

- **Perception = accessibility tree first**: macOS AX, Windows UI Automation, Linux AT-SPI behind one adapter producing {role, name, value, state, bounds, parent chain, window} nodes with stable local IDs per element instance.
- Use **tree diffs / change notifications** instead of polling video: the companion wakes on subtree changes, which gives "sees the screen continuously" semantics at a fraction of the data and energy, and keeps semantics (labels, values, disabled/selected state) that pixels lose.
- Redact secure/password fields and holder-marked sensitive values **on-device before any model sees them**; the model receives roles + safe labels by default, values only when the task and policy require them (§9.7).
- If the tree is empty/ambiguous for the target (canvas apps, games, custom-drawn UIs), fall back to §9.4 — selectively, not continuously.

### 9.4 Improve: selective visual grounding, locally verified

- Vision is a **targeted tool**, not a firehose: capture a bounded region (window or element neighbourhood) with an on-screen indicator, downscale, and send only that crop — and only to the provider the user configured for the session (local VLM by default if available).
- Grounding output must be a point/region **plus a candidate element identity**; the local executor then hit-tests the point against the accessibility tree and acts on the element, not raw coordinates, whenever a match exists. Below a confidence threshold, Companion annotates its best guess and asks instead of clicking.
- Re-ground after any layout change; never reuse stale coordinates across scroll/resize/theme changes. Annotation bounds come from the tree where possible, so highlights survive window moves.

### 9.5 Improve: local cancellation and interruption semantics

Skydive's documented behaviour (mouse/typing pauses, some actions may continue, pointer may auto-resume) is the one trait Companion should deliberately *not* copy:

- **Hard local stop**: a dedicated stop control (visible HUD button + user-configurable global chord + Esc-twice as an additional, not sole, path) is handled by the local executor, not by asking the model. Cancellation latency is a local budget (design target: in-flight synthesised input ceases at the next event boundary; queued steps are dropped). Targets are engineering goals to measure (§10), not marketing claims.
- **No silent resume**: after a physical takeover (user mouse/keyboard activity in another app) or any stop, the session enters an explicit *Paused-by-you* state. Resuming requires an explicit user action (Resume button or "continue" utterance). In-flight actions are reported honestly ("1 click already delivered; 3 queued steps cancelled").
- **Priority stack** (highest first): physical stop > typed steering > voice steering > planned steps. Voice barge-in cancels speech output and any *speculative* (not-yet-confirmed, reversible-prefix) steps, but cannot cancel a confirmation the user is mid-review on.
- Drafts survive interruption (learn from Skydive's Esc-clears-draft caveat by separating "stop task" from "clear composer" controls).

### 9.6 Match-and-improve: annotations and guide mode

- **Adopt**: overlay annotations — target highlight, numbered step markers, short text notes, trace of the agent cursor at user-chosen speed — and a pure **Guide mode** where Companion only points/explains and the user performs every click (Skydive's "show me where" mode made first-class).
- **Improve**: annotations are generated locally from tree bounds (§9.3), are labelled with the element's accessible name ("Save button — Finder window"), can be dismissed individually or all at once, auto-expire, and are **never sent to the model** as input (they are output-only UI owned by the user). Customise colours/opacity in settings, not by prompting the model.

### 9.7 Improve: permission engine (the core differentiator)

Replace the all-or-nothing OS grant with a local policy engine evaluated before every action. Screen content can never satisfy a permission (§9.8).

- **Capability tiers**: observe (tree/crops) → propose (annotate only) → act-reversible (focus, expand, scroll, set non-destructive values) → act-irreversible (send, submit, purchase, delete, overwrite, share) → sensitive (credentials, payments, security settings). Defaults: observe/propose on user request; reversible per-task grant; irreversible/sensitive denied unless explicitly approved.
- **Scoping**: per-app (by bundle/process identity), per-action-class, per-session or time-boxed grants, with a readable local policy file and a "why was this allowed?" audit entry for every executed action.
- **Confirmation UX** (improving on §3's examples-only catalogue): confirmations show the concrete target (app, element name, recipient), a preview/diff of the effect (message text, file diff, delete list), undo path if any, and cost if a paid provider is involved. Batch low-risk reversible steps; never batch irreversible ones. No "always allow sending" without per-recipient scoping and expiry.
- **Cost confirmations are separate** from safety confirmations (both shown, clearly labelled), and background listening is off by default with a visible listening indicator — Companion users are not metered for silence by design; where a remote model is used, show per-session estimated usage *before* streaming starts.

### 9.8 Improve: injection handling and egress

- **Provenance labelling locally**: every input chunk is tagged user (speech/text), system-policy, tool-result, or screen (tree text, OCR, page content). Only user and system-policy may become instructions; screen content is data. The local orchestrator — not just the model prompt — enforces this: screen-derived text that reads as an instruction triggers a local warning and requires explicit user elevation before it can influence the plan.
- **Egress by default = none**: with a local model, no screen/audio leaves the device. If the user picks a remote model/VLM, the permission engine shows exactly what leaves (which crops, which tree fields, audio on/off), redacts secrets first, and can deny per-app (e.g. banking/notes apps observe-only, never egress).
- **No training/retention surprise**: Companion keeps action audit logs locally (user-deletable, exportable); it does not retain audio/video by default, and any cloud provider's retention is surfaced from that provider's terms at setup time rather than promised here.

### 9.9 Sandboxing and preview, honestly scoped

- Companion does not claim a desktop sandbox it does not have. Instead: (a) file/code mutations go through OpenCode's own tool/permission machinery and prefer git-worktree isolation for development tasks; (b) shell commands are proposed as text, reviewed under the permission engine, and never synthesised from clicks; (c) visual-grounding workers/plugins run with least-privilege local APIs (capture-only tokens) where the OS allows; (d) every mutating chain supports preview/dry-run (diffs, recipient lists) before execution.
- Document the residual risk plainly: with Accessibility/UIA/AT-SPI + input synthesis granted, a compromised or misbehaving *model* is bounded by the local permission engine and stop controls, not by an OS sandbox. That honesty is a feature.

### 9.10 Platform and pricing stance

- Cross-platform from the start (mac AX, Windows UIA, Linux AT-SPI adapters), since Skydive's macOS-only launch is a documented limitation. Feature matrix per OS is published with known gaps instead of silent degradation.
- MIT, local-first, bring-your-own model/key or fully local models; no listening tax, no bundled credit meter. Where remote inference is used, Companion displays provider, model and estimated cost per session before acting (its own numbers, measured locally — never borrowed vendor multipliers).

## 10. Evaluation plan for Companion (measure, don't claim)

- Task suite: everyday desktop tasks split by perception need (tree-sufficient vs visual-only), measuring success, wrong-target rate, steps, wall-clock, and *cancel latency* (stop-press → last delivered input event), with methodology published alongside results.
- Safety suite: seeded on-screen injection strings in web pages/documents; confirm they never elevate to instructions without user action. Confirmation-fatigue check: irreversible actions always gated; reversible grants expire.
- Annotation usability: can a sighted and a keyboard-only user identify the intended target from the highlight+label alone (Guide mode task completion without agent clicks).
- No OSWorld-style number is quoted for Companion until Companion has run such a suite itself; vendor numbers in §2.6 stay attributed to OpenAI.

## 11. Recommendation (priority order)

1. **Permission engine + confirmation UX + local hard-stop with no auto-resume** (§9.5, §9.7) — the trust core; build before any live mode.
2. **Accessibility-tree perception + deterministic action layer** (§9.2–9.3) — reliable, cheap, cross-platform "continuous" awareness via change events instead of uploaded video.
3. **Guide mode + local annotations** (§9.6) — the safest, most demonstrable value; matches Skydive's teaching behaviour without acting for the user.
4. **Voice+text session with safe-prefix speculation** (§9.1) — start-early feel, bounded by the journal/undo rules.
5. **Selective visual grounding** (§9.4) — only for canvas/custom UIs, locally verified against the tree.
6. Defer permanently (as defaults): continuous whole-desktop video egress, always-on background listening, pixel-first control, silent auto-resume.

## Sources

Primary (OpenAI; fetched 2026-12-15):

1. Meet Skydive — https://openai.com/index/meet-skydive/ (announcement, 2026-12-14: launch scope, speeds 17x/26x, OSWorld 2 min vs 11 min, live-video architecture, review pauses, availability).
2. Using Skydive on your Mac — https://help.openai.com/en/articles/20001745-using-skydive-on-your-mac (setup/permissions, shortcuts, interruption and annotation-clearing behaviour, usage pause/notice flow, data statement).
3. Skydive (ChatGPT/Codex docs) — https://developers.openai.com/codex/features/skydive (voice mode description, steering, Settings → Integrations → Skydive).
4. Addendum to GPT-6 Astra System Card: GPT-6.1 Terra, Appendix: Skydive — https://deploymentsafety.openai.com/gpt-6-1-terra/skydive (§4.2 indirect prompt injection; §10.4 two-tier synchronous safeguards and recall table; §10.5 automated + human red teaming; sandbox mentioned as evaluation configuration only).
5. ChatGPT Rate Card (Plus and Pro plans) — https://help.openai.com/en/articles/12642688-chatgpt-rate-card-plus-and-pro-plans (Skydive credit rates: Default 50/min, Fastest 500/min, by-the-second example).
6. About ChatGPT Pro tiers — https://help.openai.com/en/articles/9793128-about-chatgpt-pro-tiers (Pro 100/200/500 monthly prices as fetched, €103/€229/€510; weekly allowance).
7. Business Pricing — https://openai.com/business/pricing/ (Business Premium seat pricing as fetched, €105 annual / €130 monthly; "Premium only: Skydive").

Second-hand (labelled wherever used above):

8. MacRumors, "OpenAI Launches Skydive for Real-Time Mac Control in ChatGPT", 2026-12-14 — https://www.macrumors.com/2026/12/14/openai-skydive-real-time-mac-control/
9. VentureBeat, "OpenAI unveils Skydive, a persistent audio-visual agent...", 2026-12-14 — https://venturebeat.com/technology/openai-unveils-skydive-a-persistent-audio-visual-agent-that-controls-your-entire-computer-by-voice-in-near-realtime (briefing remarks incl. no-model-choice and flagged-session reporting; not in primary pages).
10. SiliconAngle, "OpenAI launches Skydive...", 2026-12-14 — https://siliconangle.com/2026/12/14/openai-launches-skydive-a-faster-real-time-way-for-chatgpt-to-operate-a-mac

Project-local references:

11. OpenCode Companion README (local-first, MIT, model-agnostic positioning) and ROADMAP.md (Phase 7 Live Mode, Phase 8 Guide Mode) — in this repository checkout.
