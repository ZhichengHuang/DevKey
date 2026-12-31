# 在 Rust UI 测试的步骤之间检查锁屏

适合把已有测试拆成短步骤的 Rust 和 Tokio 项目。例如在 A 操作共享窗口中的 B，先由机主确认两端原桌面和当前窗口，再让测试程序逐步调用。只在 B 本地执行测试时，可以只在 B 启动一份本地观察。

**能力边界**。此库能阻止下一次通过 `Run::step`、`Run::step_with_review` 或 `Run::step_with_live_review` 调用的动作。另可在可安全取消的异步等待中使用 `Run::step_monitored` 或 `Run::step_monitored_with_review`。库无法撤销已发出的点击、终止阻塞调用、后台子任务或其他进程，无法判断共享窗口是否仍连接、有焦点或显示了登录界面。不要用它向认证窗口输入内容。远程登录前请另行停止测试、录屏和截图，并确认没有排队的输入。已中断的 Run 不能恢复。

## 先用空步骤演练

下载同一提交的 [Apple Silicon 工具包](../../.github/kit/MAC-TOOLS.md)，按说明核对摘要。在本人控制的目录保留 devkey-ui-rehearse 与 devkey-lock-check 两个原始文件，不要混用旧版本。用普通桌面用户进入该目录执行。

```sh
./devkey-ui-rehearse local
```

1. 保持桌面可见，预期约 20 秒完成 20 次空步骤，退出码 0。命令只等待，不访问应用窗口。
2. 重新运行，看到第一行 completed 后，按 Control + Command + Q 锁屏并保持至少 5 秒。由本人正常解锁，核对演练已结束且未启动下一步，退出码为 2。若当前系统没有提供锁屏信号，或返回 Unknown，请先在机器旁[单独检查观察工具](../../docs/paired.md#先独立检查锁屏标志)，不要据此启用真实输入。
3. 可选双机演练须先满足[受限 SSH 连接条件](../../docs/remote-desktop.md#可选地从-a-查询-b)。在 A 上单独核实 SSH 配置别名 devkey-ui-b、主机指纹和测试用户。B 上的服务端应把该连接限制为固定命令 `/Users/tester/Tools/DevKey/devkey-lock-check mcp --screen-watch`。预编译演练只支持这个别名和路径。若不匹配，请在 B 使用 local，或审查并调整[源码里的固定设置](examples/devkey-ui-rehearse.rs)再自行构建。不要放宽 SSH 权限或授权交互式 shell。
4. 在 A 执行 `./devkey-ui-rehearse pair`。在两台机器旁分别演练只锁 B、只锁 A、关闭 B 的专用观察连接。每次重新开始前确认两端桌面。B 发生异常应见 Second，A 发生异常应见 Local。任一端失败都应停止，不能回退到单机模式。断开屏幕共享本身不一定改变锁屏信号，须独立测试。

只有 cycle-pair、mcp-cycle-pair、mcp-return-pair、mcp-review-pair、mcp-wait-pair、mcp-recheck-pair、recheck-pair、pair、step-pair、restart-pair、restart-live-pair、guard-pair、guard-review-pair、watch-pair、follow-pair 和 wait-pair 会请求连接第二台机器。命令不读取手机配对、钥匙串或任何屏幕内容。工具不保存日志。退出码 1 表示用法或启动错误，2 表示观察未通过。退出码 0 只表示空步骤结束，不能据此启动真实测试。

### 两台 Mac 连接速度不同时

双机演练、观察和等候在首次连接及后续每轮都并行检查。先收到有效读数的一端约半秒后再查，直到另一端也有读数。若正在读取，会先核对这次回复。演练和观察期间，先连上的一端报告锁屏或观察中断时立即结束，无需等另一端就绪。等候模式会跟踪锁屏变化，直到两端都就绪才显示首组状态。

例如 A 先报告锁屏，在 B 连接过程中机主解锁了 A。若首组有效读数显示两台均未处于锁屏，wait-pair 返回 noInitialLock。即便 A 有 previouslyLocked 记录也需保持暂停，另行核实两台原桌面。

初始化与首次联合检查共用 12 秒。每次从发出状态请求到采用读数须少于 2 秒，包括等待另一端的时间。后续每轮共用 2 秒，刷新不会延长时限。收到任一端回复后若已过去半秒仍不能完成联合核对，必须取得新的读数，否则停止。等候期间同一轮中先锁屏又解锁，按 previouslyLocked 处理。这个时限只适用于观察通道，无法据此判断屏幕共享连接是否正常。

## 让已有测试脚本逐步检查桌面

`devkey-ui-steps` 是独立的 Rust 进程。它观察锁屏信号，与受信的测试程序交换步骤编号和检查结果。测试程序仍负责操作目标应用。先在原桌面上核对测试用户、连接、窗口、焦点和计划。**默认一旦发现锁屏就结束本轮**。可由本人选择在操作员终端复核后继续。不会自动解锁，不向 Agent 开放继续测试的 MCP 权限。

### 先用无输入脚本确认连接

在 Apple Silicon Mac 的同一份[工具包](../../.github/kit/MAC-TOOLS.md)中保留 `devkey-ui-steps`、`devkey-lock-check` 和 [devkey_steps.py](examples/devkey_steps.py)。核对来源、摘要和版本后，在工具目录用普通用户运行。下面的脚本只记录编号，约 12 秒。用 Control + Command + Q 锁屏一次，保持至少五秒，再由本人解锁。检查调用记录是否停在中断处。

```sh
python3 -I - <<'PYTHON'
import runpy, time
run_steps = runpy.run_path("devkey_steps.py")["run_steps"]
def record(index):
    print("step", index, flush=True)
    time.sleep(0.6)
    return True
run_steps([lambda i=i: record(i) for i in range(1, 21)])
PYTHON
```

- 单机在实际执行 UI 测试的 Mac 上运行。若 A 上的脚本通过系统屏幕共享操作 B，先按本文开头验证专用 SSH 观察连接，再给 `run_steps` 添加 `pair=True`。双机共享同一轮，任一端失联、返回未知或缺少连续读数都会停止。不要回退到单机。
- 示例适配器只依赖 Python 标准库。已有 Python 测试可用 `runpy.run_path("/绝对路径/DevKey/devkey_steps.py")["run_steps"]` 载入。先传入两个已有的只读检查函数，例如 `run_steps([check_project, check_window], pair=True)`。传函数本身，不要提前调用。再按需选择少量安全步骤。所有设备、脚本、工程和终端都须由本人控制。
- 每轮固定 1 到 100 个同步回调。每个回调仅执行一个极短、可核对的操作，明确成功才返回布尔值 `True`。建议少于一秒。不可使用异步队列、重试、后台输入、持续截图、录屏或需跨步确认的不可逆操作。回调期间可能锁屏，工具无法中止正在执行的回调。应在动作自身核实窗口和目标，避免使用盲目的全局键鼠输入。
- 任意异常、中断、脚本退出或超时均结束本轮。若某步已发出但结果不明，请按可能已经生效处理。脚本不得在异常处理、测试框架重试或 Agent 中自动重开整轮。成功才返回总步数。工具不判断 UI 结果，也不读取或传送回调内容。

### 解锁后查脚本停在哪一步

在运行脚本的 Mac 上用 `report=` 指定新的绝对路径。平时不写记录。下面用空步骤演练，启动后可以在第一个步骤出现时手动锁屏。若已核实专用双机连接，可给 `run_steps` 增加 `pair=True`，在 B 锁屏。解锁后在 A 核对末尾几行。

```sh
python3 -I - <<'PYTHON'
from pathlib import Path
import runpy, tempfile, time
steps = runpy.run_path("devkey_steps.py")
report = Path(tempfile.mkdtemp(dir=Path.home(), prefix="devkey-test-")) / "progress.jsonl"
print("报告保存在", report, flush=True)
def check():
    time.sleep(0.6)
    return True
try:
    steps["run_steps"]([check] * 20, report=report)
finally:
    if report.is_file():
        print(*report.read_text().splitlines()[-3:], sep="\n")
PYTHON
```

其他客户端在命令尾部加 `--report /绝对路径/progress.jsonl`，若使用 `--review`，将其放在 `--report` 前。请用本人独占的本地目录（0700），核实路径、所有者、ACL 和备份范围。工具拒绝父目录为符号链接、组或其他用户有权限、或目标已存在的路径。按 0600 新建。写入失败会终止本轮，已经执行的操作仍可能生效。每轮使用新文件，用后自行删除。记录不上传，也不含地址、操作内容、随机口令或屏幕信息。手机端看不到这份文件。

每行一个 JSON 对象。按 sequence 自 1 连续读取。step 是计划中的位置，0 表示首次检查。completed 是已经确认的步数。pair 标明双机模式。side 为 local 时检查 A，second 时检查 B。reason 可能为 locked、previouslyLocked、disconnected 或 coverageLost 等。观察连接中断时无法确定桌面是否锁屏。

| 最后事件 | 如何核对 |
| --- | --- |
| started 或 stopped 且 phase 为 initial | 尚未开始步骤，检查观察连接和登录用户 |
| stopped 或 paused，phase 为 before | 本次未发出该步，先处理锁屏或断连 |
| stopped 且 phase 为 action | 没有有效成功回执，动作可能已生效 |
| stopped 或 paused，phase 为 after | 回调已返回成功，后续核对未完成。先只读检查效果 |
| pending | 开始握手前已写入。进程若消失，无法断定本步有没有执行 |
| reviewed | 人工复核已通过。before 仍需重新握手，after 已核实效果 |
| confirmed 或 complete | 本步已通过事后检查或人工确认。只有 complete 且脚本也正常返回才表示全轮完成 |

例如 B 在第二步回调成功后报告曾锁屏，末行会包含 `"step":2,"completed":1`、`"phase":"after"`、`"side":"second"`。不要根据 completed 再做第二步。日志可被本地用户修改，缺行、截断或末行不完整时视作结果未知。所有行均为 `resumeAllowed=false`。工具不会从记录恢复任务，不能据此让 Agent 自动重放。

### 人工复核后继续脚本

仅在可信、独占的交互终端由本人主动设置 `review=True`，例如将上方演练的最后一行改为 `run_steps([lambda i=i: record(i) for i in range(1, 21)], pair=True, review=True)`。单机去掉 `pair=True`。无人值守、终端由 Agent 控制或无法及时切回目标窗口时保持默认设置。控制终端不能证明回答者身份。

1. 启动时所有桌面必须通过检查。若在步骤边界发现锁屏，先确认脚本停在边界，并暂停其他自动输入、截屏和录制。在 [iPhone 或另一台 Mac](../../docs/remote-desktop.md#连接并解锁) 上回到原会话并本人认证。结束临时远控，保留测试依赖的共享连接。
2. 两端连续至少两秒未见锁屏后，核实原窗口、上一步结果和计划，按控制终端显示的提示输入一次性整行。不要输入密码或让 Agent 代答。动作前显示 `START`，核实该步尚未发出才确认。动作后显示 `DONE`，只有脚本已返回成功且本人独立确认效果才确认。结果不明请按回车停止。
3. 确认后立即切回目标窗口。工具沿用原观察连接复查至少五秒。复查通过后，动作前中断会重新检查尚未发出的同一步，动作后中断只会进入下一步。提示和复查期间再次锁屏、答错或断线都会停止。锁屏后的等候、答复和复查共用 120 秒。没有重新连接或重放选项。

**真机检查**　先做空步骤，分别只锁 A、只锁 B、断开观察通道，再测复核时重锁和核实效果后继续。核对编号没有重复。切断屏幕共享连接不一定会锁屏。若关闭共享后脚本仍会误操作，请不要接入真实输入。观察进程最长五分钟，过期应停止。

### 其他语言的管道协议

固定启动同目录 `devkey-ui-steps local COUNT` 或 `devkey-ui-steps pair COUNT`。仅由本人选择时末尾加 `--review`。标准输入和输出必须使用独立管道，按 ASCII 单行传输，每行含换行最多 64 字节。禁止附加参数、提前发送或重用回复。以下 N 从 1 开始，R 和 S 为每次新生成的 16 位大写十六进制比较值。

| 收到 | 客户端行为 |
| --- | --- |
| `ready N R` | 核对计划位置并立即回复 `check N R`，尚不执行动作 |
| `begin N S` | 只在确认是本次请求、从发送 check 至今不到一秒且子进程仍在线时执行第 N 步一次。成功后立即回复 `ok N S`，失败时直接停止 |
| `pause N Before/After Local/Second Locked/PreviouslyLocked` | 每组斜线只取一个值。只在已选择人工复核时接受，保持暂停，不向管道发送答复 |
| `reviewed N Before` | 等同一步的新 ready。之前不可已收到该步的 begin |
| `reviewed N After` | 该步已经成功返回且人工确认，等待 done，禁止重试 |
| `done N` | 结束本步，等待下一步或 complete |
| `complete COUNT` | 核对总数与进程退出码 0，均匹配才算本轮完成 |

每次管道问答上限两秒。收到 stop、非法顺序、意外 EOF 或其他异常时立即停止，不依靠旧记录继续。测试脚本须独立设置超时、限制消息长度并正确关闭和回收子进程。退出码 1 表示启动条件不满足，2 表示检查或协议中断。控制终端上的确认不会通过管道发给客户端。

## 锁屏时取消异步等待

例如 A 上的测试正在等 B 的窗口就绪，任一端锁屏时应放弃当前等待。先在本人控制的终端运行 `./devkey-ui-rehearse guard-local`。已核对专用连接的双机环境可在 A 运行 `./devkey-ui-rehearse guard-pair`。演练只等待十秒，无需真实窗口。

1. 保持桌面可见。预期先收到 guardStarted，再收到 guardComplete，退出码 0。两条 JSON 都有 uiTested 和 resumeAllowed，始终为 false。
2. 重开演练，看到 guardStarted 后由本人锁屏，核实收到 lockObserved，退出码 2。phase 为 during 表示取消等待。side 为 local 或 second，reason 为 locked 或 previouslyLocked。双机模式分别只锁 A、只锁 B 复测。
3. 再次启动，主动断开 B 的专用观察连接。预期观察错误或中断，退出码 3。若超过观察总时限则为 4。初始连接失败和等待前检查未通过分别标记 initial 与 before。进程意外退出、没有结束记录或记录异常时同样停止一切后续步骤。

在已建立的 Run 上，把需要保护的等待放入闭包。实际使用时换成可通过丢弃 Future 安全取消的非阻塞等待，例如等待测试框架发来只读的就绪信号。

```rust
use devkey_ui_checkpoints::{MonitoredError, Run};
use std::time::Duration;

async fn wait_once(run: &mut Run) -> Result<(), MonitoredError<()>> {
    run.step_monitored(|| async {
        tokio::time::sleep(Duration::from_secs(10)).await;
        Ok(())
    }).await
}
```

- 启动前核对两端。等待期间，每轮核对结束约半秒后再次读取。正在读取时不推进等待，锁屏或连接异常会丢弃等待。两秒采样间隔限制和 120 秒总时限覆盖等待及事后核对，无法保证发现采样间的所有锁屏。
- Before 表示闭包未创建动作。During 表示等待被终止。After 表示动作已成功返回，但独立的事后核对失败，演练中显示 after。Action 表示动作自身失败，Ended 表示本轮已结束。发生任何错误或取消后，后续步骤都不会执行。
- 持续观察只约束本次 Future。不要传入已启动的任务、同步阻塞调用、必须完整执行的操作或会排队输入的动作。不得依据退出码自动继续。停止输入与采集后，本人核实原桌面、窗口和既有操作效果，才能另起一轮。需要在取消后沿用观察连接时，用下一节的模式。

## 取消等待后复核原桌面

假设 A 正通过「屏幕共享」等待 B 的应用就绪。若 B 锁屏，想先取消本次等待，再通过原连接了解两端是否仍有锁屏信号，可在 A 上运行以下一条演练命令。双机命令需先配置并核实专用 SSH 连接。

```sh
./devkey-ui-rehearse guard-review-local
./devkey-ui-rehearse guard-review-pair
```

1. 看到 guardStarted 后，在十秒内锁定一端。lockObserved 的 phase 为 during，表示本次等待已取消。暂停其他自动输入、截图和录制。若为 before，等待尚未创建。若为 after，等待已经返回，但结束检查没有通过。初始检查失败时工具直接退出。
2. 由本人在原桌面完成 macOS 认证。可断开临时认证用的远程连接，再看 observing 中两端的读数。单机模式的 second 为 null。双机模式任何一端再次报告 locked 或 previouslyLocked，都会重新计算连续两秒的观察时间。
3. 达到条件后只输出 reviewRequired，退出码仍为 2。确认共享窗口、实际用户、焦点及之前的输入效果，再由人决定是否另起一轮。工具不会自动重试、解锁、截图或恢复原任务。始终无锁且检查通过时才有 guardComplete。
4. 中断或一端失联返回 3，超时返回 4。等待过程与后续复核共用 120 秒，不因出现锁屏或再次锁屏而重新计时。遇到断线不会重连或改用单机。缺少最终记录时按未确认处理。

Rust 项目可把框架的只读等待和通知回调一起传入。请使用可安全丢弃的 Future。回调须快速返回，不要在里面等待设备或启动新动作。

```rust
use devkey_ui_checkpoints::{MonitoredError, MonitoredReview, Run};
use std::future::Future;

async fn observe_wait<F: Future<Output = Result<(), ()>>>(
    run: &mut Run,
    wait: impl FnOnce() -> F,
    notify: impl FnMut(MonitoredReview),
) -> Result<(), MonitoredError<()>> {
    run.step_monitored_with_review(wait, notify).await
}
```

MonitoredReview::Paused 在首次有效锁屏读数后发出，不等另一台机器回复。during 的等待在通知前就已被丢弃。Observing 仅提供信号。Finished(Ok(())) 表示可以人工复核，调用本身仍返回原始中断错误。外部取消观察时可能没有 Finished。

## 区分动作前和动作后的锁屏

例如 A 上的测试点击了 B 上的「提交」，点击回调已返回成功，随后的检查发现 B 曾锁屏。**即使 completed 仍是 1，也不能据此重做第 2 步。** 原连接的锁屏观察无法证明点击是否送达。请在本人确认两端桌面和焦点后，先只读检查已提交的结果。

用空步骤演练这个流程，无需打开待测 App。与 local、pair 相比，以下模式在有效锁屏信号后会继续使用原观察进程。单机先运行第一条。只有已按上文核对受限连接时，才在 A 上单独运行第二条。

```sh
./devkey-ui-rehearse step-local
./devkey-ui-rehearse step-pair
```

1. 在两端确认使用原登录桌面，暂停其他程序的自动输入、截图和录制。首次检查通过后，每个空动作约一秒，共 20 步。看见第一条 stepConfirmed 后在其中一端手动锁屏。初次检查时就已锁屏会直接得到 initialCheckFailed。
2. 看到 lockObserved 时确认操作已停止，保留程序。phase 为 before 表示本步未创建动作，after 表示动作已返回成功但事后检查未通过。step 从 1 开始，completed 只数前后都核对过的步骤。例如下方为模拟输出，实际中断的步骤和时点会有差异。
3. 由本人[连接原会话并认证](../../docs/remote-desktop.md#连接并解锁)。观察进程不更换连接。任一端重锁会重新累计两秒，整段等候从触发中断的那次检查开始，最多 120 秒。观察连接能核对控制台信号，无法识别共享窗口、目标应用或焦点。仍需人工核对。
4. 收到 reviewRequired 也会中止本轮。确认上一步的实际结果后再决定如何开展下一轮。不要让其他程序根据退出码或计数自动恢复。

```json
{"event":"stepConfirmed","step":1,"completed":1,"sequence":1,"pair":true,"uiTested":false,"resumeAllowed":false}
{"event":"lockObserved","phase":"after","side":"second","reason":"previouslyLocked","step":2,"completed":1,"sequence":2,"pair":true,"uiTested":false,"resumeAllowed":false}
```

按行读取 JSON，每条 sequence 加一。lockObserved 后，完整的联合读数会产生 observing，local 和 second 的含义与下方[双机等候](#暂停后同时等候两台-mac)相同。中断前后不重连，不降为单机。结果中的 uiTested 和 resumeAllowed 始终为 false。若记录缺失、动作执行时进程退出或顺序异常，不能推断最后一次动作是否执行。

| 终止事件 | 退出码 | 处理 |
| --- | --- | --- |
| rehearsalComplete | 0 | 20 个空步骤均已核对，没有操作真实应用 |
| reviewRequired | 2 | 锁屏后观察到连续两秒未见锁屏，仍需本人复核原桌面和上次结果 |
| initialCheckFailed、observerFailed 或 interrupted | 3 | 未开始或中断，保留暂停状态，核查用户、会话、进程与连接 |
| timeout | 4 | 在时限内未观察到稳定读数，保留暂停状态 |

启动或用法错误返回 1。初始检查失败时 step 为 0。若锁屏与另一端的观察故障同时发生，可能只报告故障。

## 人工核对后从原计划继续

这项功能只适用于接入本库的 Rust 测试。先在没有真实 UI 动作时演练。原来的 `step-local`、`step-pair` 和 Codex MCP 都保持原有的停止行为。新命令只做三个各约三秒的空等待，不能指定外部程序。

```sh
# 在本机交互终端选一条，双机须已核对本文开头的受限连接
./devkey-ui-rehearse restart-local
./devkey-ui-rehearse restart-pair
```

1. 在两台 Mac 旁先确认测试账户、桌面和目标。看到第一个空步骤开始后，手动锁定其中一台。等暂停通知，在原会话中由本人完成认证。停止其他自动化、录屏和截图。
2. 两端连续至少两秒没有锁屏信号后，本人核实原桌面、共享窗口、应用、焦点、最后一个动作的实际效果，结束手机远程控制。只有确认安全时才在原终端输入提示的整行，包含本次随机后缀。它只是防止旧输入被误用，不验证操作者身份。不确定时按回车退出，不要让 Agent 代填。
3. `START` 表示本步尚未启动，下轮从这一步开始。`DONE` 仅用于本步已经返回成功、且本人独立核对效果的情况，下轮从下一步开始。比如在第 2 步完成点击后检测到锁屏，确认只提交了一次才选 `DONE`，下一步为 3。没有回执、效果不明确或业务操作仍在进行就停止。
4. 程序重新连接原范围的观察进程，建立连接后再连续复查至少 5 秒。人工核对、重连和复查共用 120 秒。任一端重锁、断线、超时或收到错误确认都会停止。首次启动就锁屏时没有可继续的步骤。退出码 0 只表示空等待结束，1 表示启动或用法错误，2 表示演练停止。

### 让 Rust 测试保存中断位置

通过 `step_with_review` 或 `step_monitored_with_review` 执行每一个步骤。只有动作开始前、或动作返回成功后检测到锁屏，并在同一组连接上完整观察到稳定恢复，才会产生 `review_point()`。异步动作中途被取消、回调报错、观察丢失、旧版无复核步骤或进程退出都不能用这个入口继续。状态只保留在原进程内，不写入磁盘。

```rust
use devkey_ui_checkpoints::{Observer, OperatorReview, RestartError, Run};

// 由测试程序从人工复核界面获得 review。只接受操作人明确选择的
// NotStarted { step } 或 EffectVerified { step }。不能从锁屏信号推导。
async fn after_human_review(
    stopped: Run,
    review: OperatorReview,
    new_local: Observer,
    new_second: Option<Observer>,
) -> Result<Run, RestartError> {
    stopped.restart_after_review(review, new_local, new_second).await
}
```

- 调用方必须独立验证操作者、同一份不可变测试计划、原机器与账户、观察程序路径和连接身份。库只验证步骤号、阶段、观察端数量和新观察结果。双机不能退回单机。新连接无法证明旧会话没有切换。没有可信人工确认通道时保持暂停。
- `restart_after_review` 消耗已停止的 Run，即使失败也不能重复使用。返回新的 Run 后，**只按 `next_step()` 给出的从 1 开始的编号**选择原计划条目，并让新一轮的步骤前检查通过。新一轮的 `completed()` 重新从 0 计数，只统计这一轮通过事后检查的回调，不能作为计划下标。参看[演练代码](examples/support/restart.rs)。
- 库不保存回调、参数、目标窗口或应用返回值，无法识别调用方给错的动作。对支付、发布等不可重复操作仍须核对业务回执并使用应用的防重复机制。动作已经发出但结果不明时，不得重放。

## 在人工确认期间沿用原连接

适用于 A 正通过屏幕共享测试 B，担心在核实上一步效果时任何一台又锁过屏的场景。上面的 restart-pair 在本人确认后建立新连接，无法观察两次连接之间的变化。希望确认期间也检查锁屏时，使用本节的独立命令。原连接中断后没有切换到重连模式的选项。

```sh
# 单机演练
./devkey-ui-rehearse restart-live-local

# 双机演练。先按本文开头核实专用 SSH 别名、远端固定命令与用户
./devkey-ui-rehearse restart-live-pair
```

仅限交互终端和三个空步骤。收到暂停提示后，停止两端的真实输入、截图和录制。本人解锁原桌面，结束手机远控，核实共享连接、焦点、用户、计划和动作结果。两端连续至少两秒未见锁屏且再次核对通过后，才显示一次性确认行。沿用上文的 START 和 DONE 规则。效果不明请按回车停止。确认行不能用作身份凭据，不能交给 Agent 输入。

- 从发现锁屏的那轮步骤检查开始，等候、人工确认和最后复查共用 120 秒。请为确认后的复查预留至少 5 秒和通信时间。工具在等答复期间约每半秒核对一次，收到答复后立即复查，再观察至少 5 秒。期间若发现任一端重锁、曾短暂锁屏、读数过期或连接丢失，整次演练停止。
- 真机验证时先在两端旁完成一次正常演练，确认每个空步骤只执行一次。再单独演练提示已出现但还未回答时锁 A、锁 B 和断开 B 观察通道。另测答复后 5 秒内锁 B。每次异常都应停止且不进入下一步，不要再向已经结束的提示输入文字。请独立核对屏幕共享窗口，观察工具无法判断其内容和焦点。

### 接入 Rust 测试

每次 `step_with_live_review` 消耗一个 Run。动作须是短小、完整的单步。此入口只在动作前后检查，不会取消执行中的动作。以下示例使用空步骤，调用方负责接入自己的人工确认界面，确保只接受测试负责人的本次答复。

```rust,no_run
use devkey_ui_checkpoints::{
    LiveStep, LiveStepError, OperatorReview, ReviewPoint, Run, StepReview,
};

async fn one_step<D: Future<Output = Option<OperatorReview>>>(
    run: Run,
    stop_input_and_recording: impl Fn(),
    ask_operator: impl FnOnce(ReviewPoint) -> D,
) -> Result<(Run, LiveStep<()>), LiveStepError<()>> {
    run.step_with_live_review(
        || async { Ok::<(), ()>(()) },
        |event| {
            if let StepReview::Paused(_, _) = event {
                stop_input_and_recording();
            }
        },
        ask_operator,
    ).await
}
```

- 回调必须立即返回，确认使用异步、可随时丢弃的等待。取消后销毁旧提示，不缓存确认，不启动独立 UI 操作。Finished 只表示初次等候的结果，仍需等待整个方法返回。
- 正常完成返回 `LiveStep::Completed(value)`。若发生暂停，`NotStarted` 仅匹配动作前，`EffectVerified` 仅匹配动作成功返回后，步号也须相同。返回 `None` 代表放弃。验证成功返回 `LiveStep::Reviewed(point)` 和新一轮 Run，保留原连接，不重放旧动作。两种成功情况都只按返回的 `Run::next_step()` 选择相同计划的下一项，实际执行前还会再次检查。
- 错误或取消不会返回可继续的 Run。暂停期间即使一直未见重锁，也不能证明原屏幕共享窗口已恢复。观察和实际输入之间仍有时间差。动作或外部效果不确定时，停止测试并独立核实。

## 提前观察两台 Mac 的锁屏中断

适合通过屏幕共享测试 B 的 Codex 或其他测试程序。先完成上面的双机空步骤演练。让测试程序在 A 启动下列命令作为**单独的子进程**，从启动起异步逐行接收标准输出。仅本机时用 `watch-local`，不发起 SSH 连接。

```sh
./devkey-ui-rehearse watch-pair
```

例如，两个观察进程都已连续采样，B 随后出现短暂锁屏。程序读到下面两行后结束。

```jsonl
{"event":"watching","pair":true,"sequence":1,"uiTested":false,"resumeAllowed":false}
{"event":"lockObserved","pair":true,"sequence":2,"side":"second","reason":"previouslyLocked","uiTested":false,"resumeAllowed":false}
```

- 两端并行查询，第一次完整采样间隔通过后才发第一行 watching。此后每轮结束约半秒再查。pair 必须与选择的模式一致，sequence 从 1 开始逐行加 1。watching 仅表示观察仍在进行，不代表原窗口、焦点或共享连接正常。不要据此恢复测试。
- 任一端报告锁屏，立即发出 lockObserved（退出码 2）。side 为 local 或 second，分别代表 A 或 B。reason 为 locked 或 previouslyLocked。若两台同时中断，只报告先收到的一端，另行复查两台。若进入观察时已锁屏，可直接收到结束事件。
- 观察失败为 observerFailed，连接或采样间隔异常也可能报 interrupted（退出码 3）。两端共用 120 秒总期限，含启动，超时为 timeout（退出码 4）。全局中断和超时的 side 与 reason 为空。参数或启动错误可能直接退出。**任何退出都要停止后续操作**。
- 测试程序必须自行停掉输入、录屏和截图，保留最后已确认的步骤。设置独立时限，建议启动后 15 秒仍无记录、后续 2 秒未收到下一条、事件异常、序号不连续、管道中断或退出时立即暂停。不要积压输出或把退出码当成通过测试的条件。命令无法暂停其他进程。希望在每一步前后主动检查的 Rust 程序可直接使用下文的 Run。
- 首次只做观察，先关掉所有输入和录制。观察到 watching 后依次用不同轮次测试只锁 B、只锁 A 和断开 B 的观察连接。暂停后重新核对两台的状态。仍有机器锁屏时按下节等候本人认证，短暂锁屏后也要检查原桌面及上一步结果。

## 保留原连接等候解锁

如果测试程序既需要收到锁屏通知，又需要在本人解锁后复核原会话，可在测试开始前用下面的命令。按[空步骤演练](#先用空步骤演练)核对专用连接。只在本机观察时将 follow-pair 换成 follow-local。

```sh
./devkey-ui-rehearse follow-pair
```

测试程序必须异步逐行读取子进程输出。不要等到命令退出时才查看。示例中 A 仍未见锁屏信号，B 已锁屏。

```jsonl
{"event":"watching","pair":true,"sequence":1,"uiTested":false,"resumeAllowed":false}
{"event":"lockObserved","pair":true,"sequence":2,"side":"second","reason":"locked","uiTested":false,"resumeAllowed":false}
{"event":"observing","pair":true,"sequence":3,"local":"noLockSignal","second":"locked","uiTested":false,"resumeAllowed":false}
```

1. 先检查模式、顺序和时限，沿用[提前观察](#提前观察两台-mac-的锁屏中断)的停止规则。首次采样就锁屏时第一行可直接是 lockObserved。任一端明确锁屏或曾短暂锁屏，会尽快发送一次 lockObserved，无需等待另一端响应。此时立即停止两端输入、截屏和录制。**不要等到进程结束。**
2. 保持读取同一进程。每次联合检查后输出 observing，重复锁屏不会再发第二次 lockObserved，只会重置两秒的复核计时。单机时 second 为 null。全程只使用启动时的观察连接。工具不会尝试重连、切换用户或登录。由本人通过[原桌面](../../docs/remote-desktop.md#连接并解锁)完成系统认证。
3. 当所有参与端连续至少两秒未见锁屏，输出 reviewRequired 并以 0 退出。机主仍需检查原窗口、共享连接、焦点和最后一个动作的实际结果。不要自动继续或重放步骤。若收到 observerFailed、interrupted、timeout 或记录中断，保持暂停。退出码沿用下表，不会产生 noInitialLock。
4. 初始化、观察和锁屏后的等候总计最多 120 秒。没有锁屏也会超时，不能用超时判断测试成功。短暂锁屏可能落在采样间隙。该模式不能判断共享窗口是否断开，也不能代替测试程序停止操作。

Rust 程序可直接使用 `follow_until_review`。回调需迅速返回，向控制测试的任务转发 FollowEvent，不能阻塞等待人工确认。连接关闭、取消观察或事件转发失败时一律保持暂停。

## 暂停后同时等候两台 Mac

例如 A 上的 Codex 正通过共享窗口测试 B。先暂停测试、排队的输入、录屏和截图，记下最后一个已确认的步骤。下列命令**不会替你暂停其他进程**。只有看到锁屏后再开始等待。先按[空步骤演练](#先用空步骤演练)核对两端的工具、别名和固定命令。在 A 的普通测试账户运行。

```sh
./devkey-ui-rehearse wait-pair
```

若测试只在 B 本地运行，在 B 使用 `./devkey-ui-rehearse wait-local`，不会尝试 SSH。两种命令均创建全新的观察连接，无法证明暂停前后的会话相同。每次等待期间，各自的观察进程只认首次读到的控制台会话。机主可用 iPhone 的 Screens 或另一台 Mac [连接原桌面](../../docs/remote-desktop.md#连接并解锁)，本人核对用户名并完成系统认证。

**如何读输出**　以下为仅 B 锁屏、机主随后解锁的一次示例。每行是一份 JSON。local 是 A，second 是 B，单机时 second 为 null。只有信号变化时才重复输出 observing。

```jsonl
{"event":"observing","local":"noLockSignal","second":"locked","uiTested":false,"resumeAllowed":false}
{"event":"observing","local":"noLockSignal","second":"previouslyLocked","uiTested":false,"resumeAllowed":false}
{"event":"observing","local":"noLockSignal","second":"noLockSignal","uiTested":false,"resumeAllowed":false}
{"event":"reviewRequired","initial":{"local":"noLockSignal","second":"locked"},"lockObserved":{"local":false,"second":true},"relockObserved":{"local":false,"second":false},"uiTested":false,"resumeAllowed":false}
```

- locked 表示当前采到锁屏。previouslyLocked 表示当下未见锁屏、但上次读取以来曾采到锁屏。noLockSignal 表示本次未见锁屏，可能漏掉短暂变化，也无法验证系统是否提供锁屏信号。
- 最多等 120 秒，包含连接初始化时间。两端并行查询，每轮结束后约半秒再查。至少一端首次明确报告锁屏才会等待。所有参与端连续至少 2 秒报告 noLockSignal，才提示人工复核。任一端报告当前或曾经锁屏都会重新计时，总期限不变。
- 每个观察进程在两次请求之间继续采样。切换用户、采样中断、连接失效、超时及不可信的回复均停止等待。双机模式不会退回单机。等待期间只检查桌面锁屏信号，不读取窗口、屏幕内容、证书或钥匙串。

| 退出码 | 最后一个事件 | 如何处理 |
| --- | --- | --- |
| 0 | reviewRequired | 由本人确认两台原桌面、共享窗口、焦点和最新操作结果，先做只读核对 |
| 1 | 可能没有事件 | 检查参数、可执行文件和启动环境 |
| 2 | noInitialLock | 开始时未见明确锁屏，勿据此判断桌面可以操作 |
| 3 | observerFailed 或 interrupted | 检查原会话、连接与采样连续性，保持测试暂停 |
| 4 | timeout | 本轮等待结束，检查机主是否仍需处理登录或网络问题 |

不要将退出码 0 与下一步操作用 `&&` 串联。即使收到 reviewRequired，测试仍保持暂停。原 Run 不能继续使用。由本人确认后，按实际结果决定新一轮从哪一步开始。不要自动重放未确认的操作。

在 Rust 测试调度程序里可独立调用 `wait_for_review(local, second, changed).await`。传入新的 Observer，changed 是只接收 Signals 的短回调，用于显示进度。该函数消耗连接，成功时返回 `Ok(())`，不保留上一次的动作。回调不应阻塞、执行测试或控制桌面。

**两台真机验收**　在两台机器旁先用空步骤演练。只锁 B，在 A 启动 wait-pair，确认 second 为 locked 后正常解锁 B。再测试只锁 A、先后解锁两端、稳定期内重新锁屏和中途断开 B 的观察连接。若需要预留锁屏时间，可在 A 的测试终端先执行 `sleep 15 && ./devkey-ui-rehearse wait-pair` 再手动锁屏。只记录脱敏事件和退出码。屏幕共享断开未必改变锁屏信号，另行检查窗口。

## 提前观察一次锁屏和返回

由本人按[手机远控演练步骤](../../docs/remote-desktop.md#从锁屏前演练到断开远控)操作。测试须全程暂停。命令行用 cycle-local 或 cycle-pair，Codex 分别用 mcp-cycle-local 或 mcp-cycle-pair。Rust 可调用 `observe_lock_cycle(local, second, emit).await`。传入第二端时只观察 B 的锁屏与返回，A 出现锁屏也会中止。回调必须迅速返回，不要在其中等待人工确认。

| CyclePhase | 命令行 phase | 条件 |
| --- | --- | --- |
| Baseline | baseline | 开始核对原连接，首次读取和首个完整间隔均须未见锁屏 |
| WaitingForLock | waitingForLock | 可由本人锁定目标机。仅有短暂锁屏历史会停止 |
| WaitingForReturn | waitingForReturn | 采到目标机当前锁屏，等候本人认证与完整无锁屏间隔 |
| VerifyClear | verifyClear | 保持原观察连接至少 15 秒，任何一端再锁屏、采样中断或更换会话都停止 |

终端输出每个阶段的 observing 行和一个最终结果。Codex 只返回最终结果。核对 `check=lockCycle` 和预期的 scope、target。只有 `reviewRequired` 对应退出码 0 和 Rust 的 Ok，仍需本人核实桌面。lockObserved 退出码 2，观察故障 3，超时 4，启动失败 1。两分钟期限包含建立连接和复查。观察器不读取远控软件的连接记录，复查窗口从采样结果起算。无法证明未采样时段没有发生切换。

## 解锁后复查

机主已经解锁并断开远程控制时，先保持测试暂停。选用 `./devkey-ui-rehearse recheck-local` 或已配置的 `./devkey-ui-rehearse recheck-pair`。这项检查覆盖新的观察窗口，适合在等候程序开始前已经解锁的情况。不能自动从 noInitialLock 转入复查。见[操作步骤与返回值](../../docs/remote-desktop.md#解锁后复查是否重锁)。

Rust 接口 `recheck_after_return(local, second).await` 消耗新连接。所有观察端就绪后，连续至少五秒未见锁屏才返回 `Ok(())`，只提示本人复核。观察到锁屏，包括准备期间和两个读数之间的短暂锁屏，立即以 `WatchEnd::Observer` 结束。整个过程中断或超时都应停止。不会生成 Run 或确认此前操作。

在 Codex 中按需独立选择 mcp-recheck-local 或 mcp-recheck-pair，只提供一次 recheck_ui_after_return。请按实际范围调用并核实 scope 与 check。不要将复查成功解释为曾经解锁、可重放操作或已取得控制权。

## 沿用原连接观察解锁后的五秒

在测试已暂停时，Rust 调用 `observe_ui_return(local, second).await`。Codex 使用[单独配置](../../docs/remote-desktop.md#等候解锁后沿用原连接复查)的 mcp-return-local 或 mcp-return-pair。两者都需要首组读数中有当前锁屏或连接期间看到的历史锁屏。初始就没有锁屏证据会停止。共用原连接和 120 秒期限，首个两端都未见锁屏的完整区间之后还需连续观察至少五秒。期间任何锁屏都终止检查，包括在最后一次采样才发现的历史锁屏。

`ReturnReport.initial` 是首组完整读数。`waiting_history` 只覆盖进入五秒复查之前的完整观察。`checking_clear_window` 表示已进入复查，不能据此判断结果。检查 `outcome` 了解停止原因，成功也只提示本人核对原桌面、焦点和上一步效果。该调用消耗观察连接，不返回测试执行器。

## 在 Codex 中等候

需要在等候和复查之间选择时，可用 [mcp-review-local 或 mcp-review-pair](../../docs/remote-desktop.md#固定配置下选择等候或复查)。两项共用一次有效调用，失败或取消也会用掉机会，不自动接续。原单项配置可继续使用。

Rust 调用方需要区分准备期间的锁屏时，用 `wait_for_review_report` 代替 `wait_for_review`，检查返回的 `outcome`。若为 `Err(WaitError::NoInitialLock)`，`cleared_during_startup()` 可返回含 `PreviouslyLocked` 的首组完整读数。没有完整首组时 `initial` 为 None。两种接口都只在首轮存在当前锁屏时才开始通知回调。开始等候后，可从 `WaitReport.history` 读取每台机器的 `locked` 和 `relocked`。这些字段描述曾经观测到的事件。回调只传递发生变化的汇总，无法从回调重建所有采样。

按[单机与双机配置说明](../../docs/remote-desktop.md#用-codex-同时等候两台-mac)为 devkey_ui 选择 mcp-wait-local 或 mcp-wait-pair。两者只提供 wait_for_ui_review，调用时才启动观察进程。每条 MCP 连接最多一次有效调用，复用 wait_for_review 的原会话检查与共同期限。工具不连接已有的 Run，不观察调用前的空档，不会返回可继续执行的 Run。可在源码根目录用 .github/kit/check-ui-review.py 验证模拟进程，指定 --codex 可验证本机 Codex 客户端。

新版 `wait_for_ui_review` 在取得完整初始锁屏记录后，按端返回 `lockObserved` 和 `relockObserved`。local 是运行 Codex 的 Mac，second 是第二台，单机时为 null。后一项为 true 表示同一端先报告过锁屏，至少一个完整观察间隔未见锁屏，然后再报告锁屏，包含间隔内的短暂锁屏。A 解锁后 B 第一次锁屏不算任何一端重锁。连续锁定、只看到一次锁屏解除或采样遗漏也可能得到 false。旧版或没有完整初始锁屏记录时可能缺少此项。

新版 `wait-local` 和 `wait-pair` 的最后一行也会给出相同的历史字段。双机连接速度不同时，先连上的一端会继续采样。例如 B 在 A 接入期间先锁屏、随后有一次完整间隔未见锁屏、之后又短暂锁屏。如果首组完整读数里 A 仍锁着，等候会开始，报告中的 `relockObserved.second` 为 true。即使连续两行汇总没有变化，也要查看最终报告。若任一端中断，只保留双方都已完成核验的轮次，不能用上次结果推断当前状态。首组读数没有当前锁屏时仍返回 `noInitialLock`，不会生成重锁结论。

报告人工复核前，工具重新检查两端的观察进程和各自最后一次读数。任一进程已退出、请求耗时达到两秒或读数已满 500 毫秒时，保持暂停。SSH 观察进程仍在运行也无法证明屏幕共享窗口可以操作。 等候中断时，先检查 side 和 reason（若有）。连接退出可见 disconnected，读数过期可见 timeout。两种情况都不能推断桌面是否仍锁定。

在 step_monitored 和 step_monitored_with_review 中，等待任务每次被唤醒准备执行时也会检查已知的观察子进程退出。若已退出，任务以 During 结束，已发生的输入或外部效果仍需人工复查。观察和实际输入之间存在时间差，回调仍须短小、可取消。

## 嵌入测试程序

在自己的项目中引入本目录，将路径换为已核对的本地源码目录。

```toml
[dev-dependencies]
devkey-ui-checkpoints = { path = "../DevKey/integrations/ui-checkpoints" }
tokio = { version = "1", features = ["macros", "process", "rt", "time"] }
```

以下片段在已有 Tokio 运行时中使用。helper 是已核对的 devkey-lock-check 绝对路径，第二台机器应使用独立、全新且由本测试独占的连接。可参照[完整示例](examples/devkey-ui-rehearse.rs)创建受限传输。仅单机测试时传入 None。双机连接失败时必须返回错误。

```rust
use devkey_ui_checkpoints::{Observer, Run, StepError};
use std::path::Path;

async fn test_steps(helper: &Path, second: Option<Observer>) -> Result<u64, &'static str> {
    let local = Observer::local(helper).map_err(|_| "本机观察启动失败")?;
    let mut run = Run::start(local, second).await.map_err(|_| "请先核对两个桌面")?;
    for _ in 0..3 {
        let result = run.step(|| async {
            // 在这里执行单个短操作并等待它完成。此处只是演练。
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            Ok::<(), ()>(())
        }).await;
        if let Err(error) = result {
            eprintln!("已核对的步骤数 {}", run.completed());
            return Err(match error {
                StepError::Before(_) => "下一步尚未启动",
                StepError::After(_) => "动作已返回成功，请人工核实结果，勿重放",
                StepError::Action(_) => "动作失败，先检查是否部分执行",
                StepError::Ended => "本轮已中止",
            });
        }
    }
    Ok(run.completed())
}
```

把动作放在闭包内，不能预先启动。回调失败或已开始的 step 被取消时，本轮随即结束。由调用方记录最后一个已核实步骤和需要人工复查的动作。不要记录原始错误中可能包含的业务数据。Stop 提供 side 和 reason，多个异常同时出现时只报告首先发现的一项。

- 专用观察进程只接收 MCP 初始化和 get_screen_status。连接开始时限 12 秒，每次状态检查时限 2 秒。双端并行读取。使用新进程，不能复用 Codex 已初始化的管道。
- 每次调用前后需要同一观察连接连续采样。Locked 表示当前锁定，PreviouslyLocked 表示两次检查之间曾锁屏。Unknown、观察中断、超时、连接异常、旧协议或不一致回复同样停止。超过五分钟没有有效查询，观察段会到期。更短的锁屏也可能发生在采样间隙。
- 观察为只读。它不授权恢复操作。先[由本人连接原会话并认证](../../docs/remote-desktop.md#连接并解锁)，核对窗口、焦点和上次实际效果，确认安全后另起新一轮。构建签名问题请另查[签名文件与身份](../../docs/apple.md#一次排查锁屏和打包中断)。

### 在步骤中保留原连接

需要在一次调用里收到暂停通知和后续观察时，将上方的 step 换为 step_with_review。下例的最后一个参数用于将事件交给调用方。通知处理必须快速返回，例如向本地状态机发送暂停信号。不能在回调里等待本人操作、控制桌面或启动其他动作。

```rust
use devkey_ui_checkpoints::{Run, StepError, StepReview};

async fn one_step(run: &mut Run, notify: impl FnMut(StepReview)) -> Result<(), StepError<()>> {
    run.step_with_review(|| async {
        // 在这里执行一次短动作，等待它完成。此例不产生任何输入。
        Ok(())
    }, notify).await
}
```

收到 StepReview::Paused 时立即暂停外部自动化。若另一端回复很慢，该通知可以先于完整读数到达。StepReview::Observing 只包含两端的锁屏信号。StepReview::Finished(Ok(())) 只表示可以人工复核。锁屏后的返回值始终是原 StepError::Before 或 StepError::After，后续调用为 Ended。复核期间的额外故障由 Finished(Err(...)) 报告。没有有效锁屏信号的错误可直接返回，调用方必须处理返回值。任务被取消时可能没有最后的通知，按动作结果未知处理。

## 从源码构建与检查

在仓库根目录用相同的目标目录构建两个程序。不要从不受信任的可写目录运行。Mac 需要 Apple Silicon 和 Xcode 命令行工具。

```sh
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked --manifest-path devkey/Cargo.toml --example devkey-lock-check
cargo build --locked --manifest-path integrations/ui-checkpoints/Cargo.toml --example devkey-ui-rehearse --example devkey-ui-steps
cp integrations/ui-checkpoints/examples/devkey_steps.py "$CARGO_TARGET_DIR/debug/examples/"
bash .github/kit/check-ui-checkpoints.sh "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check"
```

自动测试用内存管道模拟两端信号，还运行两个本机观察子进程与一次 local 演练。独立模拟进程验证 step-local 的动作阶段、计数和禁止重放，以及 follow-local 在锁屏后继续使用原连接、通知顺序、重锁、断线和异常回复。Linux 应拒绝读取桌面。CI 不连接 SSH，不执行真实 UI 操作。需要额外使用实际设备完成上文演练。
