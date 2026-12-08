# Artemis 标题交互：原生驱动模型（设计笔记）

2026-12-08。基线 `fork-main-integration` HEAD `5707a656`。只读证据：`启动程序.exe`
反汇编（RVA 均指 PE 映像内偏移，`adis.py` 读，从不执行）与仓外解出的
`system/first.iet`、`system/ui.asb`、`system/adv/mainloop.lua`、`system/ui/title.lua`、
`system/ui/button.lua`、`system/adv/keyconfig.lua`、`system/csv_android.tbl`。素材副本留在
`~/.pc2android/analysis/residue/`，游戏目录全程只读。

本篇只回答一个问题：`system/first.iet` 的 `*title` 块在 `[stop]`（第 55 行）之后，
原生引擎靠什么驱动标题画面、输入与「开始」。它冻结了适配器下一批的改动面。

## 1. 帧驱动：一个 tick 函数，脚本状态分派

引擎的每帧推进是**同一个函数** `0x14f510`（下称 tick）。tick 里与脚本有关的三段：

| 位置 | 动作 | 证据 |
| --- | --- | --- |
| `0x14f644..0x14f67a` | 遍历 `[engine+0x8c]..[engine+0x90]` 的 0x20 字节登记项，逐项 `call [ecx+4]` | 0x14f654..0x14f668 |
| `0x14f68c` | 触发 `onEnterFrame`（`[engine+0x3970]` 槽） | 0x14f68c..0x14f6e3 |
| `0x14f807..0x14f812` | `eax = [engine+0xb60]`（脚本状态），`cmp eax, 0xe`，`jmp [eax*4+0x551080]` | 0x14f807..0x14f812 |

状态跳表 `0x151080` 共 15 项（状态 0..14）：

| 状态 | 目标 |
| --- | --- |
| 0 | `0x14f819`（唯一进队列的入口） |
| 1, 3, 4 | `0x14fc16` |
| 2 | `0x1509e9` |
| 5/6/7/8 | `0x150aa8`/`0x150b80`/`0x150ce5`/`0x150d78` |
| 9..13 | `0x1503bb` |
| 14 | `0x14f7c5`（退出） |

**队列只在状态 0 被消费。** `0x14f819` 读队列长度 `[engine+0xb1c]`，非零就跳
`0x14fb57`；全函数只有这一处 `jne 0x54fb57`，即状态 1/3/4… 都不取队列。

## 2. 队列的形状与消费顺序

队列在 `engine+0xb0c`（`_Map` 风格的三字头，元素 0x40 字节，一元素一块）：
`+0xb10` `_Map`、`+0xb14` `_Mapsize`、`+0xb18` `_Myoff`、`+0xb1c` `_Mysize`。

`0x14fb57..0x14fbe6` 是**先取队首、再执行**：

1. `0x14fb57..0x14fb82` 取 `_Map[(_Mapsize-1) & _Myoff]` 指向的元素，复制 0x40 字节到
   栈上局部 `[ebp-0x6c]`；
2. `0x14fb8e..0x14fba8` 用同一索引对队首元素调一次虚函数（`push 0` + `call [eax]`，
   析构形态）；
3. `0x14fbaa..0x14fbbf` 做 `pop_front`：`--_Mysize`，归零则 `_Myoff = 0`，否则
   `++_Myoff`；
4. `0x14fbc5..0x14fbd7` 把局部复制体推入栈（`sub esp,0x40`）并以 `push 0`、
   `ecx = engine` 调 `0x154e70`——**和 `e:tag` 用的是同一个原生标签派发器**；
5. `0x14fbeb` 重新读状态，`jmp 0x54f7fa` 回到状态分派。

因为第 5 步回到分派而不是回到取流，**一次 tick 内队列被清空后才轮到脚本流前进一项**。
适配器把队列挂在 `[wt]` 后面（`vm.rs` `step` 的 `if self.waiting`），形状相近，触发点不同。

## 3. `e:tag` 与 `e:enqueueTag` 是两个动作

luabind 登记链在 `0x1bc0d4..`（`push 体; push 名` 成对，名串取自 `.rdata`）：

| 名 | 名串 RVA | 体 RVA | 体做什么 |
| --- | --- | --- | --- |
| `tag` | `0x3d8468` | `0x1c0620` | 表转标签（`0x1c0665 call 0x1c0760`），成功后 `ecx=[edi+0x20]`（engine）、`push 0`、`0x1c0691 call 0x154e70` —— **立即派发** |
| `enqueueTag` | `0x3e1768` | `0x1c06c0` | 同样转换，成功后 `ecx = engine + 0xb0c`、`0x1c072b call 0x17ef40` —— **入队** |

`0x17ef40` 是 deque 的 `push_back`（`[ebx+0x10]` 与 `[ebx+8]` 比较后 `call 0x1839b0`
取新块）。派发器 `0x154e70` 的入口闸门：`[tag+0x20]==0` → `0x1557d3`；`[engine+0x33d4]==0`
→ `0x15550e`；第二实参（`e:tag` 与队列都是 `push 0`）非零 → `0x15550e`；标签名首字节
`0x0b`（编译器内部跳转标记）→ `0x15550e`。

框架侧的 `eq` 不是派发器字段，只是 `tag()` 助手的转辙器
（`system/adv/func.lua:4-6`：`if p.eq then e:enqueueTag(p) else e:tag(p) end`）。

**适配器把两者合并了**：`bindings.rs` 的 `"tag" | "enqueueTag" => self.enqueue(...)`
（第 989 行）让 `e:tag` 也入队。这是本批的根因 D1。

## 4. `[stop]` 是什么

原生 `stop` 处理器 `0x157690`：

- `0x1576b8..0x1576fc`：按 `[engine+0x24]/+0x25/+0x26` 与 `[engine+0x33d0]` 选一条路径，
  对层集合调 `[edi+0xe4]`（隐藏窗口层集合 `+0x3450` 或 `+0x3544`）；
- `0x157715..0x157726`：`eax = [engine+0xb60]`；`cmp eax,0xd`（13）则跳过；
  否则 `[engine+0xb64] = eax`（记前值），`[engine+0xb60] = 3`；
- `0x157730..0x157743`：`[engine+8]` 的 `vtable+0x18(0)`，再 `0x15773c call 0x1434f0`
  （调试跳读闸门）；
- `0x157770`：`[engine+0x3421]` 非零则 `0x15777f call 0x145d20(0,0)`；
- **不碰 `engine+0xb0c` 队列，也不清空它。**

状态 3 的 tick 路径 `0x14fc16` 因此不取队列。所以「脚本停在 `[stop]`」的语义是：
**流停了，队列留着，帧还在走，输入还在收**。

## 5. 标题画面怎么被组装起来

`system/first.iet` 的 `*title` 块（第 51–57 行）：

```
*title
[loading off logo]
[lydel id="2"]
[calllua function="title_init"]
[stop]
```

`title_init`（`system/ui/title.lua:4-66`）在 `[calllua]` 里做四件事：

1. `csvbtn3("ttl1", "500", csv.ui_title)`（`title.lua:31`）建按钮层集合；
2. `scr.uifunc = 'ttl1'`、`title_page()`（`title.lua:32-33`）切普通/おまけ两页；
3. `flg.ui = {}`、`setonpush_ui(true)`（`title.lua:36-37`）装键盘/手柄推入；
4. `e:tag{"var", name="t.bgm"}` 与 `e:tag{"jump", file="system/ui.asb",
   label="title1_next"}`（`title.lua:53-56`；android 走 `title_android`）。

第 4 步是 `e:tag`，**原生在其内部立即派发**：`jump` 处理器（`0x1577a0`）读 `label`
与 `file`，经 `0x1579f7 call 0x144a30`（`0x144a99 call 0x154360` 定位标签）把脚本游标
搬到 `system/ui.asb` 的 `title1_next`。于是 `first.iet` 第 55 行的 `[stop]` **不是下一条**。

`ui.asb` 侧（`asb_dump.py` 的项号）：

| 项 | 内容 | 源行 |
| --- | --- | --- |
| 226 | `*title1_next` | 323 |
| 227 | `calllua title_button` | 327 |
| 228 | `bgm file="$t.bgm"` | 329 |
| 229 | `uitrans 0="$t.time"` | 333 |
| 230 | `*title1_next2` | 336 |
| 231 | `calllua title_cursor` | 337 |
| 232 | `allkeyon` | 338 |
| 233 | `stop` | 338 |

即**标题画面的稳态就是再一个 `[stop]`**：按钮已建、按键已放（`allkeyon` 只是
`allkeystop = nil`，`system/adv/system.lua:173`），等输入。

## 6. 输入与按钮

`csvbtn3` 给每个按钮层挂一条 `lyevent`（`system/ui/button.lua:120`）：

```lua
lyevent{ id=(id..p.id..'.0'), click="btn_click", over="btn_over", out="btn_out",
         name=(name), key=(k) }
```

`lyevent` 是原生标签（名串 RVA `0x3d8690`，7 字节；属性词汇块在 `0x3deb53` 起：
`click`/`rollover`/`rollout`/`dragin`/`drag`/`dragout`/`penetration`/`enable`/`disable`），
处理器 RVA 与"层命中→回调"的泵未定位（❓ 见 §9）。键盘侧另有
`setonpush`：`keyconfig.lua:382-391` 把注册改写成
`e:tag{"setonpush", key=…, handler="calllua", ["function"]="setonpush_calllua", …}`，
原生 `setonpush` 处理器在 `0x1708b0`，泵到 `setonpush_calllua`（`keyconfig.lua:85`）。

命中后链路（全是 Lua）：

`btn_click(e, param)`（`button.lua:166-198`）→ `getBtnInfo(btn.cursor).exec` →
`call_lua(param, p.exec)`。标题的每个按钮都把 `exec` 填成同一个名字
（`system/csv_android.tbl:588-598`，`csv.ui_title`：`bt_start` = 层 `500.bt.2`、
矩形 `339,628,136,66`、`exec="title_click"`；`bt_load`/`bt_config`/`bt_extra`/
`bt_cg`/`bt_event`/`bt_music`/`bt_back`/`bt_info` 同）。另有 `exit` 行
`com="key"`、`key="EXIT"`、`exec="title_exitcheck"`。

`title_click`（`title.lua:122-153`）按 `btn.cursor` 分派，`bt_start` 走
`title_start(1)`。

## 7. 开始路径

`title_start(no)`（`title.lua:291-309`）：

```lua
flg.gamestart = no
titlepage = nil
se_start()
allkeyoff()          -- allkeystop = true
delbtn('ttl1')       -- 删按钮层集合
bgm_stop(e, {})
local file = game.path.ui.."manual99"
tag{"var", name="t.manual", data=(file)}
tag{"jump", file="system/ui.asb", label="game_start"}
```

`ui.asb` 的 `game_start`（项 234–245）：

| 项 | 内容 | 源行 |
| --- | --- | --- |
| 235 | `sestop id="901" time="1500"` | 350 |
| 236–240 | `lydel` id = 1 / 500 / 600 / ui / titlecache | 352–356 |
| 241 | `lyc id="1" file=":bg/white"` | 357 |
| 242 | `uitrans 0="1000"` | 358 |
| 243 | `wait time="1000"` | 360 |
| 244 | `reset2` | 376 |
| 245 | `stop` | 377 |

`reset2`（`title.lua:313-357`）清空脚本栈到 `first.iet *top`、清 `scr`/`extra`、
`vartable_init()`、`reset_backlog()`、`key_reset()`、`sv.delpoint()`、`adv_flagreset()`、
删 `lydel id="1"`/`"titlecache"`、铺白 `startmask`、`allkeyon()`，然后
`readScriptStart(init.start_script)` 进正篇。

所以「开始」之后不是同一条流继续，而是 `reset2` 重建整条脚本栈再进 `.ast`。

## 8. 这个模型对适配器的判定

| 编号 | 现状 | 原生 | 后果 |
| --- | --- | --- | --- |
| D1 | `bindings.rs:989` 把 `tag` 与 `enqueueTag` 同一处理，都入队 | `tag` 立即派发（`0x1c0691` → `0x154e70`），`enqueueTag` 入队（`0x1c072b`） | `title_init` 里 `e:tag{"jump", …}` 留在队列；`first.iet:55` 的 `[stop]` 先执行，`halted` 成为终态，标题脚本永不进入 |
| D2 | 队列只在 `[wt]` 之后消费（`step` 的 `if self.waiting`） | 队列在状态 0 的 tick 里**先于脚本流**清空（`0x14f819` → `0x14fb57` → `0x14f7fa`） | 没有 `[wt]` 的段落里排队的标签永远不动 |
| D3 | `[stop]` 之后 `step` 立刻返回 `Halted` 并永不前进 | 状态 3 只是"流停"：tick 继续、输入继续、后续 `e:tag{jump}` 能把游标搬走 | 标题画面与开始按钮无入口 |

D1 与 D2 的**可观测差异只有一处**：`e:tag` 在 Lua 调用**内部**生效（原生），还是
在该 Lua 项返回后、下一条流项之前生效（适配器可行方案）。差别只在
"Lua 函数在 `e:tag` 之后继续读游标"这种写法；零售语料里 `e:tag{"jump"}` 都写在
函数末尾（`title.lua:56`、`title.lua:308`），故按后者落地并把偏差记在此处。

### 第一步（最小闭环）范围

落地 D2 的触发点：`step` 每次取流项**之前**先把队列清空（一项一项派发，受 `budget`
约束），把 `[wt]` 从"触发器"降为"一个普通等待"。这一条就能让 `title_init` 的
`jump` 在 `[stop]` 之前生效，停点从 `title:34:halted` 前进到 `ui.asb` 的
`title1_next2`（项 233，源行 338）。

同一步必须顺带处理 `csvbtn3` 的 `lyevent`：队列一旦真的清空，`lyevent` 会被派发，
而 `host_map` 现在把它记为 `Route::Open("native editor model not established")`
（`host_map.rs:279`），会按名失败。原生 `lyevent` 只做登记（同 `setEventHandler` 的
形态：登记不回调），登记面 = 层 id + `click`/`over`/`out`/`drag`/`name`/`key`，
事件词汇为 `click`/`rollover`/`rollout`/`dragin`/`drag`/`dragout`/`penetration`/
`enable`/`disable`（`0x3deb53` 起）。

## 9. 待证（❓）

1. **状态 3 的复位点**：脚本停在 `[stop]` 时，按钮侧 `e:tag{"jump"}` 之后谁把
   `[engine+0xb60]` 从 3 写回 0。候选：状态写手 `0x1558a0`（输入路径会用到）、
   状态 3 尾巴的 `0x155d90`（`0x14fc54` 之后）、`0x154e70` 的某条闸门分支。
   未定位前"点开始能进正篇"只是脚本侧可读、引擎侧未证。
2. **`lyevent` 处理器 RVA**：名串与属性词汇已定位，处理器体与"层命中→`click` 名
   回调"的泵未定位。
3. **`over`/`out` 属性名**：`csvbtn3` 传 `over`/`out`，而词汇块里是
   `rollover`/`rollout`。两者是不同命名空间（属性名 vs 事件类型）还是别名，
   未证。
4. **`call_lua(param, name)`**：`button.lua:192` 调用的助手在
   `system/adv/func.lua`（本批未解出该文件），它把 `exec` 名字交给
   `e:tag{"calllua"}` 还是直接调 Lua 全局未证。
