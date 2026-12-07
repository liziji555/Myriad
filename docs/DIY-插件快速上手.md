# 10 分钟做出你的第一个 Myriad 2.0 插件

Myriad 2.0 的设计原则很简单：**内核轻小稳固，日常该有的基础功能开箱即用，个性化想法随时用插件 DIY。**

---

## 一、Myriad 2.0 能力分层（开箱即用 vs 插件扩展）

| 层级 | 包含内容 | 说明 |
| :--- | :--- | :--- |
| **1. 核心自带（默认全开）** | 多 Harness 对话（内置 Agent / Claude Code / Codex / OpenCode / Gemini / Kimi / ACP）、13 个本地编码工具（读/写/改/搜/Shell/后台命令/待办/子代理）、审批卡与权限规则、文件检查点回滚、跨会话记忆、规划模式、MCP 接入、本地技能、2.0 三栏界面与双色 DIY 主题 | 安装即用，无需装任何插件即可完成日常开发 |
| **2. 官方基础插件（按需一键装）** | `plugins/web-reader`（联网读网页）、`plugins/safety-guard`（高危命令安全拦截）、`plugins/quick-notes`（个人便签本） | 零第三方依赖，只要本机有 `python3` 即可运行 |
| **3. 自己 DIY 插件** | 你的专属工具、工作流钩子、私有接口、观察器、自定义模型或消息渠道 | 用 `sa plugin new` 一条命令生成模板，支持 Python / TypeScript / Rust |

---

## 二、30 秒体验官方基础插件

在仓库根目录执行（服务运行中会自动热加载，服务未启动时会自动离线安装）：

```bash
# 1. 联网读取网页（给所有 Bot 增加 web_get 工具，自带内网 SSRF 防护）
sa plugin install ./plugins/web-reader

# 2. 高危命令安全守护（在执行 shell 前拦截 rm -rf /、强推 main 等危险操作）
sa plugin install ./plugins/safety-guard

# 3. 个人便签本（给 Bot 增加 note_save / note_list / note_delete 工具）
sa plugin install ./plugins/quick-notes

# 查看已安装插件
sa plugin list
```

如需给 `safety-guard` 增加你自己的禁止关键词（例如 `drop database`）：

```bash
sa plugin config safety-guard --set extra_blocked="drop database,kubectl delete"
```

---

## 三、10 分钟做出你的第一个插件

下面以创建一个 **“给 Bot 增加一个查今天日期与倒计时的工具”** 为例，全程只需 4 条命令：

### 第 1 步：生成插件工程

```bash
sa plugin new my-helper --kind tools --lang py
cd my-helper
```

脚手架会自动创建：
- `myriad-plugin.toml`：插件名、版本、权限声明、配置项；
- `plugin.py`：你的业务逻辑（已内置官方 SDK，**无需 `pip install` 任何包**）；
- `vendor/`：内置好的 `myriad_plugin` 运行时。

### 第 2 步：改写 `plugin.py`（只需 10 行）

打开 `my-helper/plugin.py`，把示例工具改成你想要的函数：

```python
import datetime
from myriad_plugin import McpServer

mcp = McpServer("my-helper", "0.1.0")
mcp.add_tool(
    "today_info",
    "返回当前日期与星期几",
    {"type": "object", "properties": {}},
    lambda _args: datetime.datetime.now().strftime("今天是 %Y-%m-%d（%A）"),
    annotations={"readOnlyHint": True, "destructiveHint": False, "idempotentHint": True, "openWorldHint": False},
)

if __name__ == "__main__":
    mcp.serve()
```

### 第 3 步：用官方协议测试检查（与 CI 同款）

```bash
sa plugin test .
```

看到 4 个绿色 `✓`（清单校验、握手心跳、工具列表与首调、热卸载清零），说明你的插件完全符合 Myriad 协议。

### 第 4 步：安装到你的 Myriad

```bash
sa plugin install .
```

安装完成后，直接在 Myriad 对话框里问 Bot：「用 `today_info` 告诉我今天几号」，就能看到你刚写的插件生效。

---

## 四、常见命令速查

```bash
sa plugin list                      # 查看所有插件状态
sa plugin test <目录>               # 本地协议兼容自检
sa plugin install <目录或git地址>    # 安装（带权限确认）
sa plugin disable <名字>            # 停用插件
sa plugin enable <名字>             # 重新启用
sa plugin logs <名字> --tail 50     # 查看插件运行日志
sa plugin remove <名字>             # 卸载（默认保留插件数据目录；加 --purge-data 彻底清空）
```

> **提示**：插件运行在独立子进程中，哪怕你写的插件崩溃或死循环，Myriad 主程序也不会受影响，熔断后会直接在插件面板与 `sa plugin logs` 里告诉你报错原因。
