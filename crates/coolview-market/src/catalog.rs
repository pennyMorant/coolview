//! Curated Top 66 Linux application catalog across 8 categories with
//! bilingual (Chinese & English) metadata, search keywords, and multi-distro
//! install methods.

use crate::model::{CpuArch, InstallMethod, MarketApp, MarketCategory, MarketOrigin, PkgManager};

fn sys(manager: PkgManager, package: &str) -> InstallMethod {
    InstallMethod::SystemPackage {
        manager,
        package: package.to_string(),
    }
}

fn sys_all(package: &str) -> Vec<InstallMethod> {
    vec![
        sys(PkgManager::Apt, package),
        sys(PkgManager::Dnf, package),
        sys(PkgManager::Pacman, package),
        sys(PkgManager::Zypper, package),
    ]
}

fn flathub(app_id: &str) -> InstallMethod {
    InstallMethod::Flathub {
        app_id: app_id.to_string(),
    }
}

fn gh(owner: &str, repo: &str, preferred_format: Option<&str>) -> InstallMethod {
    InstallMethod::GitHubRelease {
        owner: owner.to_string(),
        repo: repo.to_string(),
        preferred_format: preferred_format.map(str::to_string),
    }
}

fn official(format: &str, url: &str, supported_archs: Vec<CpuArch>) -> InstallMethod {
    InstallMethod::OfficialUrl {
        format: format.to_string(),
        url: url.to_string(),
        supported_archs,
    }
}

fn npm_cli(package: &str, binary: &str) -> InstallMethod {
    InstallMethod::NpmCli {
        package: package.to_string(),
        binary: binary.to_string(),
    }
}

fn uv_tool(package: &str, binary: &str) -> InstallMethod {
    InstallMethod::UvTool {
        package: package.to_string(),
        binary: binary.to_string(),
    }
}

fn webapp(url: &str, wm_class: &str) -> InstallMethod {
    InstallMethod::WebApp {
        url: url.to_string(),
        wm_class: wm_class.to_string(),
    }
}

fn flathub_icon(app_id: &str) -> Option<String> {
    Some(format!(
        "https://dl.flathub.org/repo/appstream/x86_64/icons/128x128/{app_id}.png"
    ))
}

fn gh_avatar(owner: &str) -> Option<String> {
    Some(format!(
        "https://avatars.githubusercontent.com/{owner}?s=128"
    ))
}

fn favicon(domain: &str) -> Option<String> {
    Some(format!(
        "https://www.google.com/s2/favicons?domain={domain}&sz=128"
    ))
}

fn tags(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

/// Returns the 66 curated Top Linux applications spanning all 8
/// [`MarketCategory`] variants.
pub fn curated_catalog() -> Vec<MarketApp> {
    vec![
        // =====================================================================
        // 1. AiAgents (21)
        // =====================================================================
        MarketApp {
            id: "antigravity".into(),
            name: "Google Antigravity".into(),
            summary_zh: "Google 推出的新一代 AI Agent 驱动开发平台与智能 IDE".into(),
            summary_en: "Google's agent-first AI development platform and intelligent IDE".into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://antigravity.google".into(),
            icon_hint: "antigravity".into(),
            icon_url: favicon("antigravity.google"),
            tags: tags(&["反重力", "antigravity", "google", "ide", "agent", "ai"]),
            methods: vec![
                official(
                    "sh",
                    "https://antigravity.google/cli/install.sh",
                    vec![CpuArch::X86_64, CpuArch::Aarch64],
                ),
                webapp("https://antigravity.google/download", "antigravity.google"),
            ],
            detect_bin: Some("antigravity".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(1),
        },
        MarketApp {
            id: "antigravity-cli".into(),
            name: "Antigravity CLI (agy)".into(),
            summary_zh: "Google Antigravity 官方命令行工具（agy），在终端编排 AI Agent 工作流"
                .into(),
            summary_en: "Official Google Antigravity CLI (agy) for terminal agentic workflows"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://antigravity.google/docs/cli".into(),
            icon_hint: "antigravity".into(),
            icon_url: favicon("antigravity.google"),
            tags: tags(&["反重力", "agy", "antigravity", "cli", "agent", "google"]),
            methods: vec![official(
                "sh",
                "https://antigravity.google/cli/install.sh",
                vec![CpuArch::X86_64, CpuArch::Aarch64],
            )],
            detect_bin: Some("agy".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(2),
        },
        MarketApp {
            id: "chatgpt".into(),
            name: "ChatGPT".into(),
            summary_zh: "OpenAI 官方 AI 对话助手，以独立桌面 WebApp 窗口运行".into(),
            summary_en: "OpenAI's official AI assistant launched as a standalone desktop WebApp"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://chatgpt.com".into(),
            icon_hint: "chatgpt".into(),
            icon_url: favicon("chatgpt.com"),
            tags: tags(&["chatgpt", "openai", "gpt", "ai", "对话"]),
            methods: vec![webapp("https://chatgpt.com", "chatgpt.com")],
            detect_bin: None,
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(3),
        },
        MarketApp {
            id: "windsurf".into(),
            name: "Windsurf".into(),
            summary_zh: "Codeium 出品的 Agentic AI 代码编辑器，深度融合 Cascade 协作流".into(),
            summary_en: "Agentic AI code editor by Codeium with Cascade multi-file workflows"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://windsurf.com".into(),
            icon_hint: "windsurf".into(),
            icon_url: favicon("windsurf.com"),
            tags: tags(&["windsurf", "codeium", "ide", "agent", "ai"]),
            methods: vec![webapp(
                "https://windsurf.com/editor/download-linux",
                "windsurf.com",
            )],
            detect_bin: Some("windsurf".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(4),
        },
        MarketApp {
            id: "lm-studio".into(),
            name: "LM Studio".into(),
            summary_zh: "一站式发现、下载并离线运行本地 GGUF 大模型的桌面工具".into(),
            summary_en: "Discover, download, and run local GGUF LLMs privately on your desktop"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://lmstudio.ai".into(),
            icon_hint: "lm-studio".into(),
            icon_url: favicon("lmstudio.ai"),
            tags: tags(&["lmstudio", "llm", "local", "本地大模型", "gguf", "ai"]),
            methods: vec![webapp(
                "https://lmstudio.ai/download?os=linux",
                "lmstudio.ai",
            )],
            detect_bin: None,
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(5),
        },
        MarketApp {
            id: "anything-llm".into(),
            name: "AnythingLLM".into(),
            summary_zh: "全能开源桌面 RAG 知识库与 AI Agent 平台，支持本地文档与多模型".into(),
            summary_en: "All-in-one open-source desktop RAG knowledge base and AI Agent platform"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::GitHub,
            homepage: "https://github.com/Mintplex-Labs/anything-llm".into(),
            icon_hint: "anything-llm".into(),
            icon_url: gh_avatar("Mintplex-Labs"),
            tags: tags(&["anythingllm", "rag", "知识库", "agent", "llm", "开源"]),
            methods: vec![gh("Mintplex-Labs", "anything-llm", Some("AppImage"))],
            detect_bin: None,
            detect_flatpak: None,
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "goose-agent".into(),
            name: "Goose".into(),
            summary_zh: "Block 开源的可扩展本地 AI 编程与自动化 Agent，原生支持 MCP".into(),
            summary_en: "Open-source extensible AI coding and automation agent by Block with MCP"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::GitHub,
            homepage: "https://github.com/block/goose".into(),
            icon_hint: "goose".into(),
            icon_url: gh_avatar("block"),
            tags: tags(&["goose", "block", "agent", "coding", "开源", "ai"]),
            methods: vec![gh("block", "goose", Some("AppImage"))],
            detect_bin: Some("goose".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "open-webui".into(),
            name: "Open WebUI".into(),
            summary_zh: "功能强大的开源自托管 AI 界面，无缝衔接 Ollama 与 OpenAI 兼容接口".into(),
            summary_en: "Extensible self-hosted open-source AI web UI for Ollama and OpenAI APIs"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::GitHub,
            homepage: "https://github.com/open-webui/open-webui".into(),
            icon_hint: "open-webui".into(),
            icon_url: gh_avatar("open-webui"),
            tags: tags(&["open-webui", "ollama", "llm", "webui", "开源", "ai"]),
            methods: vec![uv_tool("open-webui", "open-webui")],
            detect_bin: Some("open-webui".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "gpt4all".into(),
            name: "GPT4All".into(),
            summary_zh: "Nomic 开源的隐私优先本地大模型桌面客户端，支持离线文档检索".into(),
            summary_en: "Privacy-first open-source local LLM desktop app by Nomic with LocalDocs"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::GitHub,
            homepage: "https://github.com/nomic-ai/gpt4all".into(),
            icon_hint: "gpt4all".into(),
            icon_url: gh_avatar("nomic-ai"),
            tags: tags(&["gpt4all", "nomic", "llm", "本地大模型", "开源", "ai"]),
            methods: vec![gh("nomic-ai", "gpt4all", Some("AppImage"))],
            detect_bin: None,
            detect_flatpak: None,
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "lobechat".into(),
            name: "LobeChat".into(),
            summary_zh: "现代化开源多模型 AI 对话与 Agent 助手框架，支持插件与知识库".into(),
            summary_en: "Modern open-source multi-model AI chat and agent framework with plugins"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::GitHub,
            homepage: "https://github.com/lobehub/lobe-chat".into(),
            icon_hint: "lobechat".into(),
            icon_url: gh_avatar("lobehub"),
            tags: tags(&["lobechat", "lobehub", "ai", "agent", "开源", "对话"]),
            methods: vec![
                webapp("https://lobechat.com", "lobechat.com"),
                gh("lobehub", "lobe-chat", Some("AppImage")),
            ],
            detect_bin: None,
            detect_flatpak: None,
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "cursor".into(),
            name: "Cursor".into(),
            summary_zh: "内置 AI 编程助手与 Agent 模式的新一代代码编辑器".into(),
            summary_en: "AI-first code editor with inline generation and agentic workflows".into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://www.cursor.com".into(),
            icon_hint: "cursor".into(),
            icon_url: favicon("cursor.com"),
            tags: tags(&[
                "ai",
                "agent",
                "ide",
                "editor",
                "code",
                "编程",
                "编辑器",
                "大模型",
            ]),
            methods: vec![
                official(
                    ".AppImage",
                    "https://downloader.cursor.sh/linux/appImage/x64",
                    vec![CpuArch::X86_64],
                ),
                official(
                    ".AppImage",
                    "https://downloader.cursor.sh/linux/appImage/arm64",
                    vec![CpuArch::Aarch64],
                ),
            ],
            detect_bin: Some("cursor".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(1),
        },
        MarketApp {
            id: "cherry-studio".into(),
            name: "Cherry Studio".into(),
            summary_zh: "支持多模型、知识库与 MCP 的开源桌面 AI 客户端".into(),
            summary_en: "Multi-provider desktop AI client with knowledge bases and MCP support"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::GitHub,
            homepage: "https://cherry-ai.com".into(),
            icon_hint: "cherry-studio".into(),
            icon_url: gh_avatar("CherryHQ"),
            tags: tags(&[
                "ai",
                "chat",
                "llm",
                "mcp",
                "rag",
                "大模型",
                "知识库",
                "聊天",
            ]),
            methods: vec![gh("CherryHQ", "cherry-studio", Some("AppImage"))],
            detect_bin: Some("cherry-studio".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(2),
        },
        MarketApp {
            id: "chatbox".into(),
            name: "Chatbox".into(),
            summary_zh: "轻量跨平台大模型桌面客户端，支持 OpenAI、Claude 与本地 Ollama".into(),
            summary_en: "Lightweight desktop AI client for OpenAI, Claude, and local Ollama models"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::GitHub,
            homepage: "https://chatboxai.app".into(),
            icon_hint: "chatbox".into(),
            icon_url: gh_avatar("Bin-Huang"),
            tags: tags(&["ai", "chat", "llm", "openai", "claude", "聊天", "大模型"]),
            methods: vec![gh("Bin-Huang", "chatbox", Some("AppImage"))],
            detect_bin: Some("chatbox".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(6),
        },
        MarketApp {
            id: "jan".into(),
            name: "Jan".into(),
            summary_zh: "注重隐私的开源本地大模型运行与对话桌面应用".into(),
            summary_en: "Open-source offline-first desktop app to run local LLMs privately".into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::GitHub,
            homepage: "https://jan.ai".into(),
            icon_hint: "jan".into(),
            icon_url: gh_avatar("janhq"),
            tags: tags(&["ai", "local", "llm", "offline", "隐私", "本地模型", "对话"]),
            methods: vec![gh("janhq", "jan", Some("AppImage"))],
            detect_bin: Some("jan".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(8),
        },
        MarketApp {
            id: "ollama".into(),
            name: "Ollama".into(),
            summary_zh: "一键在本地拉取并运行 Llama、DeepSeek、Qwen 等开源大模型".into(),
            summary_en: "Run Llama, DeepSeek, Qwen, and other open-weight LLMs locally".into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://ollama.com".into(),
            icon_hint: "ollama".into(),
            icon_url: favicon("ollama.com"),
            tags: tags(&["ai", "llm", "local", "inference", "cli", "本地模型", "推理"]),
            methods: vec![
                sys(PkgManager::Pacman, "ollama"),
                official(".sh", "https://ollama.com/install.sh", vec![]),
                gh("ollama", "ollama", None),
            ],
            detect_bin: Some("ollama".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(3),
        },
        MarketApp {
            id: "claude-code".into(),
            name: "Claude Code".into(),
            summary_zh: "Anthropic 官方终端 AI 编程 Agent，支持代码库理解与自动重构".into(),
            summary_en: "Anthropic's agentic coding CLI for codebase exploration and edits".into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://docs.anthropic.com/en/docs/claude-code".into(),
            icon_hint: "claude".into(),
            icon_url: favicon("claude.ai"),
            tags: tags(&[
                "ai",
                "agent",
                "cli",
                "anthropic",
                "coding",
                "终端",
                "编程助手",
            ]),
            methods: vec![npm_cli("@anthropic-ai/claude-code", "claude")],
            detect_bin: Some("claude".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(4),
        },
        MarketApp {
            id: "openai-codex-desktop".into(),
            name: "OpenAI Codex".into(),
            summary_zh: "OpenAI 官方 Codex 桌面工作区客户端，多任务异步代码 Agent 协作".into(),
            summary_en: "OpenAI's official Codex desktop workspace for parallel coding agents"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://chatgpt.com/codex".into(),
            icon_hint: "codex".into(),
            icon_url: favicon("openai.com"),
            tags: tags(&[
                "ai",
                "agent",
                "codex",
                "openai",
                "desktop",
                "客户端",
                "编程",
                "chatgpt",
            ]),
            methods: vec![webapp("https://chatgpt.com/codex", "openai-codex")],
            detect_bin: None,
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(4),
        },
        MarketApp {
            id: "openai-codex".into(),
            name: "OpenAI Codex CLI".into(),
            summary_zh: "OpenAI 官方开源终端编程 Agent（@openai/codex），支持本地读写与命令执行"
                .into(),
            summary_en: "OpenAI's official open-source terminal coding agent (@openai/codex)"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://github.com/openai/codex".into(),
            icon_hint: "codex".into(),
            icon_url: favicon("openai.com"),
            tags: tags(&[
                "ai",
                "agent",
                "cli",
                "codex",
                "codex-cli",
                "openai",
                "终端",
                "编程",
            ]),
            methods: vec![
                npm_cli("@openai/codex", "codex"),
                gh("openai", "codex", None),
            ],
            detect_bin: Some("codex".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(5),
        },
        MarketApp {
            id: "gemini-cli".into(),
            name: "Gemini CLI".into(),
            summary_zh: "Google 官方开源终端 AI Agent，集成 Gemini 大模型与工具链".into(),
            summary_en: "Google's open-source terminal AI agent powered by Gemini models".into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://github.com/google-gemini/gemini-cli".into(),
            icon_hint: "gemini".into(),
            icon_url: favicon("gemini.google.com"),
            tags: tags(&["ai", "agent", "cli", "google", "gemini", "终端", "编程"]),
            methods: vec![npm_cli("@google/gemini-cli", "gemini")],
            detect_bin: Some("gemini".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(7),
        },
        MarketApp {
            id: "opencode".into(),
            name: "OpenCode".into(),
            summary_zh: "开源多模型终端 AI 编程 Agent，支持自定义 Provider 与 TUI 交互".into(),
            summary_en: "Open-source terminal AI coding agent with multi-provider TUI support"
                .into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::GitHub,
            homepage: "https://opencode.ai".into(),
            icon_hint: "opencode".into(),
            icon_url: gh_avatar("sst"),
            tags: tags(&["ai", "agent", "cli", "tui", "coding", "开源", "终端"]),
            methods: vec![
                npm_cli("opencode-ai", "opencode"),
                gh("sst", "opencode", None),
            ],
            detect_bin: Some("opencode".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(9),
        },
        MarketApp {
            id: "aider".into(),
            name: "Aider".into(),
            summary_zh: "与 Git 深度集成的终端 AI 结对编程工具，自动生成规范提交".into(),
            summary_en: "Git-native AI pair programming in your terminal with clean commits".into(),
            category: MarketCategory::AiAgents,
            origin: MarketOrigin::Official,
            homepage: "https://aider.chat".into(),
            icon_hint: "aider".into(),
            icon_url: favicon("aider.chat"),
            tags: tags(&["ai", "agent", "cli", "git", "python", "结对编程", "终端"]),
            methods: vec![uv_tool("aider-chat", "aider")],
            detect_bin: Some("aider".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: Some(10),
        },
        // =====================================================================
        // 2. DevTools (10)
        // =====================================================================
        MarketApp {
            id: "vscode".into(),
            name: "Visual Studio Code".into(),
            summary_zh: "微软出品的跨平台代码编辑器，拥有最丰富的扩展生态".into(),
            summary_en: "Popular extensible source-code editor by Microsoft".into(),
            category: MarketCategory::DevTools,
            origin: MarketOrigin::Official,
            homepage: "https://code.visualstudio.com".into(),
            icon_hint: "vscode".into(),
            icon_url: flathub_icon("com.visualstudio.code"),
            tags: tags(&["ide", "editor", "code", "dev", "开发", "编辑器", "代码"]),
            methods: vec![
                official(
                    ".deb",
                    "https://code.visualstudio.com/sha/download?build=stable&os=linux-deb-x64",
                    vec![CpuArch::X86_64],
                ),
                official(
                    ".deb",
                    "https://code.visualstudio.com/sha/download?build=stable&os=linux-deb-arm64",
                    vec![CpuArch::Aarch64],
                ),
                official(
                    ".rpm",
                    "https://code.visualstudio.com/sha/download?build=stable&os=linux-rpm-x64",
                    vec![CpuArch::X86_64],
                ),
                official(
                    ".rpm",
                    "https://code.visualstudio.com/sha/download?build=stable&os=linux-rpm-arm64",
                    vec![CpuArch::Aarch64],
                ),
                flathub("com.visualstudio.code"),
            ],
            detect_bin: Some("code".into()),
            detect_flatpak: Some("com.visualstudio.code".into()),
            stars: None,
            featured_rank: Some(11),
        },
        MarketApp {
            id: "zed".into(),
            name: "Zed".into(),
            summary_zh: "Rust 编写的 GPU 加速高性能现代代码编辑器，内置协作与 AI".into(),
            summary_en: "High-performance GPU-accelerated code editor written in Rust".into(),
            category: MarketCategory::DevTools,
            origin: MarketOrigin::GitHub,
            homepage: "https://zed.dev".into(),
            icon_hint: "zed".into(),
            icon_url: flathub_icon("dev.zed.Zed"),
            tags: tags(&["ide", "editor", "rust", "fast", "gpu", "编辑器", "开发"]),
            methods: vec![
                sys(PkgManager::Pacman, "zed"),
                official(".sh", "https://zed.dev/install.sh", vec![]),
                flathub("dev.zed.Zed"),
                gh("zed-industries", "zed", None),
            ],
            detect_bin: Some("zed".into()),
            detect_flatpak: Some("dev.zed.Zed".into()),
            stars: None,
            featured_rank: Some(12),
        },
        MarketApp {
            id: "vscodium".into(),
            name: "VSCodium".into(),
            summary_zh: "移除遥测的纯开源 VS Code 社区构建版本".into(),
            summary_en: "Community-driven telemetry-free binary build of VS Code".into(),
            category: MarketCategory::DevTools,
            origin: MarketOrigin::GitHub,
            homepage: "https://vscodium.com".into(),
            icon_hint: "vscodium".into(),
            icon_url: flathub_icon("com.vscodium.codium"),
            tags: tags(&["ide", "editor", "foss", "vscode", "开源", "编辑器"]),
            methods: vec![
                flathub("com.vscodium.codium"),
                gh("VSCodium", "vscodium", Some("AppImage")),
            ],
            detect_bin: Some("codium".into()),
            detect_flatpak: Some("com.vscodium.codium".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "alacritty".into(),
            name: "Alacritty".into(),
            summary_zh: "Rust 打造的极速跨平台 OpenGL 终端模拟器".into(),
            summary_en: "Blazing-fast cross-platform OpenGL terminal emulator in Rust".into(),
            category: MarketCategory::DevTools,
            origin: MarketOrigin::GitHub,
            homepage: "https://alacritty.org".into(),
            icon_hint: "alacritty".into(),
            icon_url: gh_avatar("alacritty"),
            tags: tags(&["terminal", "shell", "rust", "gpu", "终端", "命令行"]),
            methods: {
                let mut m = sys_all("alacritty");
                m.push(gh("alacritty", "alacritty", None));
                m
            },
            detect_bin: Some("alacritty".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "wezterm".into(),
            name: "WezTerm".into(),
            summary_zh: "支持 Lua 配置、多路复用与 GPU 加速的现代终端模拟器".into(),
            summary_en: "GPU-accelerated terminal emulator and multiplexer configured in Lua"
                .into(),
            category: MarketCategory::DevTools,
            origin: MarketOrigin::GitHub,
            homepage: "https://wezterm.org".into(),
            icon_hint: "wezterm".into(),
            icon_url: flathub_icon("org.wezfurlong.wezterm"),
            tags: tags(&["terminal", "lua", "multiplexer", "gpu", "终端", "命令行"]),
            methods: vec![
                sys(PkgManager::Pacman, "wezterm"),
                flathub("org.wezfurlong.wezterm"),
                gh("wezterm", "wezterm", Some("AppImage")),
            ],
            detect_bin: Some("wezterm".into()),
            detect_flatpak: Some("org.wezfurlong.wezterm".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "neovim".into(),
            name: "Neovim".into(),
            summary_zh: "高度可扩展的现代 Vim 分支，原生支持 Lua 插件与 LSP".into(),
            summary_en: "Hyperextensible Vim-based text editor with native Lua and LSP".into(),
            category: MarketCategory::DevTools,
            origin: MarketOrigin::GitHub,
            homepage: "https://neovim.io".into(),
            icon_hint: "neovim".into(),
            icon_url: flathub_icon("io.neovim.nvim"),
            tags: tags(&["editor", "vim", "terminal", "lua", "lsp", "编辑器", "终端"]),
            methods: {
                let mut m = sys_all("neovim");
                m.push(flathub("io.neovim.nvim"));
                m.push(gh("neovim", "neovim", Some("AppImage")));
                m
            },
            detect_bin: Some("nvim".into()),
            detect_flatpak: Some("io.neovim.nvim".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "dbeaver".into(),
            name: "DBeaver".into(),
            summary_zh: "支持 MySQL、PostgreSQL、SQLite 等百余种数据库的通用客户端".into(),
            summary_en: "Universal database tool for PostgreSQL, MySQL, SQLite, and more".into(),
            category: MarketCategory::DevTools,
            origin: MarketOrigin::Flathub,
            homepage: "https://dbeaver.io".into(),
            icon_hint: "dbeaver".into(),
            icon_url: flathub_icon("io.dbeaver.DBeaverCommunity"),
            tags: tags(&["database", "sql", "postgres", "mysql", "数据库", "开发"]),
            methods: vec![
                flathub("io.dbeaver.DBeaverCommunity"),
                gh("dbeaver", "dbeaver", None),
            ],
            detect_bin: Some("dbeaver".into()),
            detect_flatpak: Some("io.dbeaver.DBeaverCommunity".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "bruno".into(),
            name: "Bruno".into(),
            summary_zh: "离线优先、基于 Git 友好的开源 API 调试客户端（Postman 替代品）".into(),
            summary_en: "Fast, Git-friendly, offline-only open-source API client".into(),
            category: MarketCategory::DevTools,
            origin: MarketOrigin::GitHub,
            homepage: "https://www.usebruno.com".into(),
            icon_hint: "bruno".into(),
            icon_url: flathub_icon("com.usebruno.Bruno"),
            tags: tags(&["api", "http", "rest", "postman", "接口调试", "开发"]),
            methods: vec![
                flathub("com.usebruno.Bruno"),
                gh("usebruno", "bruno", Some("AppImage")),
            ],
            detect_bin: Some("bruno".into()),
            detect_flatpak: Some("com.usebruno.Bruno".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "lazygit".into(),
            name: "Lazygit".into(),
            summary_zh: "直观高效的终端 Git 交互界面，轻松管理分支、变基与暂存".into(),
            summary_en: "Simple, fast terminal UI for Git branches, staging, and rebasing".into(),
            category: MarketCategory::DevTools,
            origin: MarketOrigin::GitHub,
            homepage: "https://github.com/jesseduffield/lazygit".into(),
            icon_hint: "lazygit".into(),
            icon_url: gh_avatar("jesseduffield"),
            tags: tags(&["git", "tui", "terminal", "cli", "版本控制", "终端"]),
            methods: vec![
                sys(PkgManager::Pacman, "lazygit"),
                gh("jesseduffield", "lazygit", None),
            ],
            detect_bin: Some("lazygit".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "podman-desktop".into(),
            name: "Podman Desktop".into(),
            summary_zh: "开源容器与 Kubernetes 桌面管理平台，兼容 Docker 生态".into(),
            summary_en: "Open-source desktop GUI for containers, Podman, and Kubernetes".into(),
            category: MarketCategory::DevTools,
            origin: MarketOrigin::Flathub,
            homepage: "https://podman-desktop.io".into(),
            icon_hint: "podman".into(),
            icon_url: flathub_icon("io.podman_desktop.PodmanDesktop"),
            tags: tags(&["container", "docker", "podman", "k8s", "容器", "运维"]),
            methods: vec![
                flathub("io.podman_desktop.PodmanDesktop"),
                gh("podman-desktop", "podman-desktop", None),
            ],
            detect_bin: Some("podman-desktop".into()),
            detect_flatpak: Some("io.podman_desktop.PodmanDesktop".into()),
            stars: None,
            featured_rank: None,
        },
        // =====================================================================
        // 3. BrowsersNet (8)
        // =====================================================================
        MarketApp {
            id: "google-chrome".into(),
            name: "Google Chrome".into(),
            summary_zh: "Google 官方桌面浏览器，速度快、扩展生态完善".into(),
            summary_en: "Fast, widely compatible web browser by Google".into(),
            category: MarketCategory::BrowsersNet,
            origin: MarketOrigin::Official,
            homepage: "https://www.google.com/chrome".into(),
            icon_hint: "chrome".into(),
            icon_url: flathub_icon("com.google.Chrome"),
            tags: tags(&["browser", "web", "google", "chrome", "浏览器", "网页"]),
            methods: vec![
                official(
                    ".deb",
                    "https://dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb",
                    vec![CpuArch::X86_64],
                ),
                official(
                    ".rpm",
                    "https://dl.google.com/linux/direct/google-chrome-stable_current_x86_64.rpm",
                    vec![CpuArch::X86_64],
                ),
                flathub("com.google.Chrome"),
            ],
            detect_bin: Some("google-chrome".into()),
            detect_flatpak: Some("com.google.Chrome".into()),
            stars: None,
            featured_rank: Some(13),
        },
        MarketApp {
            id: "firefox".into(),
            name: "Firefox".into(),
            summary_zh: "Mozilla 开源浏览器，注重隐私保护与开放 Web 标准".into(),
            summary_en: "Open-source privacy-focused web browser by Mozilla".into(),
            category: MarketCategory::BrowsersNet,
            origin: MarketOrigin::System,
            homepage: "https://www.mozilla.org/firefox".into(),
            icon_hint: "firefox".into(),
            icon_url: flathub_icon("org.mozilla.firefox"),
            tags: tags(&["browser", "web", "mozilla", "privacy", "浏览器", "火狐"]),
            methods: {
                let mut m = sys_all("firefox");
                m.push(flathub("org.mozilla.firefox"));
                m
            },
            detect_bin: Some("firefox".into()),
            detect_flatpak: Some("org.mozilla.firefox".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "brave".into(),
            name: "Brave".into(),
            summary_zh: "基于 Chromium 的隐私浏览器，原生内置广告与追踪器拦截".into(),
            summary_en: "Chromium-based privacy browser with built-in ad and tracker blocking"
                .into(),
            category: MarketCategory::BrowsersNet,
            origin: MarketOrigin::Flathub,
            homepage: "https://brave.com".into(),
            icon_hint: "brave".into(),
            icon_url: flathub_icon("com.brave.Browser"),
            tags: tags(&["browser", "web", "privacy", "adblock", "浏览器", "隐私"]),
            methods: vec![
                flathub("com.brave.Browser"),
                gh("brave", "brave-browser", None),
            ],
            detect_bin: Some("brave-browser".into()),
            detect_flatpak: Some("com.brave.Browser".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "zen-browser".into(),
            name: "Zen Browser".into(),
            summary_zh: "基于 Firefox 的现代垂直标签页与工作区浏览器，美观流畅".into(),
            summary_en: "Calm, privacy-focused Firefox fork with vertical tabs and workspaces"
                .into(),
            category: MarketCategory::BrowsersNet,
            origin: MarketOrigin::GitHub,
            homepage: "https://zen-browser.app".into(),
            icon_hint: "zen-browser".into(),
            icon_url: flathub_icon("app.zen_browser.zen"),
            tags: tags(&["browser", "firefox", "vertical-tabs", "浏览器", "垂直标签"]),
            methods: vec![
                flathub("app.zen_browser.zen"),
                gh("zen-browser", "desktop", Some("AppImage")),
            ],
            detect_bin: Some("zen".into()),
            detect_flatpak: Some("app.zen_browser.zen".into()),
            stars: None,
            featured_rank: Some(14),
        },
        MarketApp {
            id: "microsoft-edge".into(),
            name: "Microsoft Edge".into(),
            summary_zh: "微软基于 Chromium 打造的跨平台浏览器，支持垂直标签与云同步".into(),
            summary_en: "Cross-platform Chromium browser by Microsoft with vertical tabs".into(),
            category: MarketCategory::BrowsersNet,
            origin: MarketOrigin::Flathub,
            homepage: "https://www.microsoft.com/edge".into(),
            icon_hint: "edge".into(),
            icon_url: flathub_icon("com.microsoft.Edge"),
            tags: tags(&["browser", "web", "microsoft", "edge", "浏览器"]),
            methods: vec![flathub("com.microsoft.Edge")],
            detect_bin: Some("microsoft-edge".into()),
            detect_flatpak: Some("com.microsoft.Edge".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "localsend".into(),
            name: "LocalSend".into(),
            summary_zh: "开源跨平台局域网文件互传工具，Linux/macOS/Windows/手机全互通".into(),
            summary_en: "Open-source AirDrop alternative for local network file sharing".into(),
            category: MarketCategory::BrowsersNet,
            origin: MarketOrigin::GitHub,
            homepage: "https://localsend.org".into(),
            icon_hint: "localsend".into(),
            icon_url: flathub_icon("org.localsend.localsend_app"),
            tags: tags(&[
                "transfer",
                "airdrop",
                "lan",
                "share",
                "局域网",
                "传输",
                "互传",
            ]),
            methods: vec![
                flathub("org.localsend.localsend_app"),
                gh("localsend", "localsend", Some("AppImage")),
            ],
            detect_bin: Some("localsend_app".into()),
            detect_flatpak: Some("org.localsend.localsend_app".into()),
            stars: None,
            featured_rank: Some(15),
        },
        MarketApp {
            id: "motrix".into(),
            name: "Motrix".into(),
            summary_zh: "全能开源下载器，支持 HTTP、FTP、BitTorrent 与磁力链接".into(),
            summary_en: "Full-featured open-source download manager for HTTP, FTP, and BitTorrent"
                .into(),
            category: MarketCategory::BrowsersNet,
            origin: MarketOrigin::GitHub,
            homepage: "https://motrix.app".into(),
            icon_hint: "motrix".into(),
            icon_url: gh_avatar("agalwood"),
            tags: tags(&["download", "torrent", "aria2", "下载", "磁力", "传输"]),
            methods: vec![gh("agalwood", "Motrix", Some("AppImage"))],
            detect_bin: Some("motrix".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "clash-verge-rev".into(),
            name: "Clash Verge Rev".into(),
            summary_zh: "基于 Tauri 的跨平台代理规则管理与网络调试客户端".into(),
            summary_en: "Tauri-based cross-platform proxy rule manager and network GUI".into(),
            category: MarketCategory::BrowsersNet,
            origin: MarketOrigin::GitHub,
            homepage: "https://github.com/clash-verge-rev/clash-verge-rev".into(),
            icon_hint: "clash-verge".into(),
            icon_url: gh_avatar("clash-verge-rev"),
            tags: tags(&["proxy", "network", "mihomo", "clash", "代理", "网络"]),
            methods: vec![gh("clash-verge-rev", "clash-verge-rev", Some("AppImage"))],
            detect_bin: Some("clash-verge".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: None,
        },
        // =====================================================================
        // 4. Social (6)
        // =====================================================================
        MarketApp {
            id: "telegram".into(),
            name: "Telegram".into(),
            summary_zh: "快速安全的多端云同步即时通讯与频道社区客户端".into(),
            summary_en: "Fast, cloud-synced messaging and community desktop app".into(),
            category: MarketCategory::Social,
            origin: MarketOrigin::Flathub,
            homepage: "https://desktop.telegram.org".into(),
            icon_hint: "telegram".into(),
            icon_url: flathub_icon("org.telegram.desktop"),
            tags: tags(&["chat", "im", "messaging", "social", "聊天", "社交", "电报"]),
            methods: vec![
                sys(PkgManager::Pacman, "telegram-desktop"),
                flathub("org.telegram.desktop"),
                gh("telegramdesktop", "tdesktop", None),
            ],
            detect_bin: Some("telegram-desktop".into()),
            detect_flatpak: Some("org.telegram.desktop".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "discord".into(),
            name: "Discord".into(),
            summary_zh: "面向开发者与游戏社区的语音、视频和文字聊天平台".into(),
            summary_en: "Voice, video, and text chat platform for communities and developers"
                .into(),
            category: MarketCategory::Social,
            origin: MarketOrigin::Flathub,
            homepage: "https://discord.com".into(),
            icon_hint: "discord".into(),
            icon_url: flathub_icon("com.discordapp.Discord"),
            tags: tags(&[
                "chat",
                "voice",
                "community",
                "gaming",
                "语音",
                "社区",
                "聊天",
            ]),
            methods: vec![
                sys(PkgManager::Pacman, "discord"),
                flathub("com.discordapp.Discord"),
            ],
            detect_bin: Some("discord".into()),
            detect_flatpak: Some("com.discordapp.Discord".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "qq".into(),
            name: "QQ".into(),
            summary_zh: "腾讯官方 Linux 原生新版 QQ 桌面客户端".into(),
            summary_en: "Official Tencent QQ desktop messenger for Linux".into(),
            category: MarketCategory::Social,
            origin: MarketOrigin::Flathub,
            homepage: "https://im.qq.com/linuxqq".into(),
            icon_hint: "qq".into(),
            icon_url: flathub_icon("com.qq.QQ"),
            tags: tags(&["chat", "im", "tencent", "qq", "社交", "聊天", "腾讯"]),
            methods: vec![flathub("com.qq.QQ")],
            detect_bin: Some("qq".into()),
            detect_flatpak: Some("com.qq.QQ".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "wechat".into(),
            name: "WeChat".into(),
            summary_zh: "腾讯官方 Linux 原生微信桌面客户端（Flatpak 沙箱打包）".into(),
            summary_en: "Official WeChat desktop client for Linux packaged via Flathub".into(),
            category: MarketCategory::Social,
            origin: MarketOrigin::Flathub,
            homepage: "https://weixin.qq.com".into(),
            icon_hint: "wechat".into(),
            icon_url: flathub_icon("com.tencent.WeChat"),
            tags: tags(&["chat", "im", "weixin", "wechat", "微信", "社交", "聊天"]),
            methods: vec![flathub("com.tencent.WeChat")],
            detect_bin: Some("wechat".into()),
            detect_flatpak: Some("com.tencent.WeChat".into()),
            stars: None,
            featured_rank: Some(16),
        },
        MarketApp {
            id: "thunderbird".into(),
            name: "Thunderbird".into(),
            summary_zh: "Mozilla 出品的开源邮件、日历与 RSS 聚合桌面客户端".into(),
            summary_en: "Open-source email, calendar, and RSS client by Mozilla".into(),
            category: MarketCategory::Social,
            origin: MarketOrigin::System,
            homepage: "https://www.thunderbird.net".into(),
            icon_hint: "thunderbird".into(),
            icon_url: flathub_icon("org.mozilla.Thunderbird"),
            tags: tags(&["email", "mail", "calendar", "rss", "邮件", "日历"]),
            methods: {
                let mut m = sys_all("thunderbird");
                m.push(flathub("org.mozilla.Thunderbird"));
                m
            },
            detect_bin: Some("thunderbird".into()),
            detect_flatpak: Some("org.mozilla.Thunderbird".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "element".into(),
            name: "Element".into(),
            summary_zh: "基于 Matrix 协议的去中心化端到端加密聊天客户端".into(),
            summary_en: "End-to-end encrypted Matrix messenger for teams and communities".into(),
            category: MarketCategory::Social,
            origin: MarketOrigin::Flathub,
            homepage: "https://element.io".into(),
            icon_hint: "element".into(),
            icon_url: flathub_icon("im.riot.Riot"),
            tags: tags(&["matrix", "chat", "e2ee", "privacy", "加密聊天", "社交"]),
            methods: vec![
                sys(PkgManager::Pacman, "element-desktop"),
                flathub("im.riot.Riot"),
            ],
            detect_bin: Some("element-desktop".into()),
            detect_flatpak: Some("im.riot.Riot".into()),
            stars: None,
            featured_rank: None,
        },
        // =====================================================================
        // 5. Productivity (6)
        // =====================================================================
        MarketApp {
            id: "obsidian".into(),
            name: "Obsidian".into(),
            summary_zh: "基于本地 Markdown 文件的双链知识库与个人笔记软件".into(),
            summary_en: "Local-first Markdown knowledge base with bi-directional links and plugins"
                .into(),
            category: MarketCategory::Productivity,
            origin: MarketOrigin::GitHub,
            homepage: "https://obsidian.md".into(),
            icon_hint: "obsidian".into(),
            icon_url: flathub_icon("md.obsidian.Obsidian"),
            tags: tags(&["notes", "markdown", "pkm", "wiki", "笔记", "知识库", "效率"]),
            methods: vec![
                flathub("md.obsidian.Obsidian"),
                gh("obsidianmd", "obsidian-releases", Some("AppImage")),
            ],
            detect_bin: Some("obsidian".into()),
            detect_flatpak: Some("md.obsidian.Obsidian".into()),
            stars: None,
            featured_rank: Some(17),
        },
        MarketApp {
            id: "logseq".into(),
            name: "Logseq".into(),
            summary_zh: "开源本地优先的大纲式双链笔记与个人知识管理工具".into(),
            summary_en: "Privacy-first open-source outliner and knowledge graph note-taking app"
                .into(),
            category: MarketCategory::Productivity,
            origin: MarketOrigin::GitHub,
            homepage: "https://logseq.com".into(),
            icon_hint: "logseq".into(),
            icon_url: flathub_icon("com.logseq.Logseq"),
            tags: tags(&[
                "notes",
                "outliner",
                "markdown",
                "pkm",
                "笔记",
                "大纲",
                "知识库",
            ]),
            methods: vec![
                flathub("com.logseq.Logseq"),
                gh("logseq", "logseq", Some("AppImage")),
            ],
            detect_bin: Some("logseq".into()),
            detect_flatpak: Some("com.logseq.Logseq".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "libreoffice".into(),
            name: "LibreOffice".into(),
            summary_zh: "功能完备的开源办公套件，包含文档、表格与演示文稿".into(),
            summary_en: "Full-featured open-source office suite for documents, sheets, and slides"
                .into(),
            category: MarketCategory::Productivity,
            origin: MarketOrigin::System,
            homepage: "https://www.libreoffice.org".into(),
            icon_hint: "libreoffice".into(),
            icon_url: flathub_icon("org.libreoffice.LibreOffice"),
            tags: tags(&[
                "office",
                "docs",
                "spreadsheet",
                "slides",
                "办公",
                "文档",
                "表格",
            ]),
            methods: vec![
                sys(PkgManager::Apt, "libreoffice"),
                sys(PkgManager::Dnf, "libreoffice"),
                sys(PkgManager::Pacman, "libreoffice-fresh"),
                sys(PkgManager::Zypper, "libreoffice"),
                flathub("org.libreoffice.LibreOffice"),
            ],
            detect_bin: Some("libreoffice".into()),
            detect_flatpak: Some("org.libreoffice.LibreOffice".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "onlyoffice".into(),
            name: "ONLYOFFICE".into(),
            summary_zh: "高度兼容微软 Office 格式（DOCX/XLSX/PPTX）的现代办公套件".into(),
            summary_en: "Modern office suite with high compatibility for DOCX, XLSX, and PPTX"
                .into(),
            category: MarketCategory::Productivity,
            origin: MarketOrigin::Flathub,
            homepage: "https://www.onlyoffice.com".into(),
            icon_hint: "onlyoffice".into(),
            icon_url: flathub_icon("org.onlyoffice.desktopeditors"),
            tags: tags(&["office", "docx", "xlsx", "pptx", "办公", "文档", "兼容"]),
            methods: vec![
                flathub("org.onlyoffice.desktopeditors"),
                gh("ONLYOFFICE", "DesktopEditors", Some("AppImage")),
            ],
            detect_bin: Some("onlyoffice-desktopeditors".into()),
            detect_flatpak: Some("org.onlyoffice.desktopeditors".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "bitwarden".into(),
            name: "Bitwarden".into(),
            summary_zh: "开源跨平台密码管理器，支持云同步与自托管 Vaultwarden".into(),
            summary_en: "Open-source cross-platform password manager with self-hosting support"
                .into(),
            category: MarketCategory::Productivity,
            origin: MarketOrigin::GitHub,
            homepage: "https://bitwarden.com".into(),
            icon_hint: "bitwarden".into(),
            icon_url: flathub_icon("com.bitwarden.desktop"),
            tags: tags(&["password", "security", "vault", "passkey", "密码", "安全"]),
            methods: vec![
                flathub("com.bitwarden.desktop"),
                gh("bitwarden", "clients", Some("AppImage")),
            ],
            detect_bin: Some("bitwarden".into()),
            detect_flatpak: Some("com.bitwarden.desktop".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "rustdesk".into(),
            name: "RustDesk".into(),
            summary_zh: "Rust 编写的开源远程桌面工具，开箱即用且支持自建中继服务器".into(),
            summary_en: "Open-source remote desktop app written in Rust with self-hostable relays"
                .into(),
            category: MarketCategory::Productivity,
            origin: MarketOrigin::GitHub,
            homepage: "https://rustdesk.com".into(),
            icon_hint: "rustdesk".into(),
            icon_url: flathub_icon("com.rustdesk.RustDesk"),
            tags: tags(&["remote", "rdp", "vnc", "rust", "远程桌面", "远控"]),
            methods: vec![
                flathub("com.rustdesk.RustDesk"),
                gh("rustdesk", "rustdesk", Some("AppImage")),
            ],
            detect_bin: Some("rustdesk".into()),
            detect_flatpak: Some("com.rustdesk.RustDesk".into()),
            stars: None,
            featured_rank: None,
        },
        // =====================================================================
        // 6. MediaCreative (8)
        // =====================================================================
        MarketApp {
            id: "vlc".into(),
            name: "VLC".into(),
            summary_zh: "全格式开源多媒体播放器，支持硬件解码与网络串流".into(),
            summary_en: "Versatile open-source media player supporting virtually every format"
                .into(),
            category: MarketCategory::MediaCreative,
            origin: MarketOrigin::System,
            homepage: "https://www.videolan.org/vlc".into(),
            icon_hint: "vlc".into(),
            icon_url: flathub_icon("org.videolan.VLC"),
            tags: tags(&[
                "video",
                "audio",
                "player",
                "media",
                "播放器",
                "视频",
                "影音",
            ]),
            methods: {
                let mut m = sys_all("vlc");
                m.push(flathub("org.videolan.VLC"));
                m
            },
            detect_bin: Some("vlc".into()),
            detect_flatpak: Some("org.videolan.VLC".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "obs-studio".into(),
            name: "OBS Studio".into(),
            summary_zh: "专业级开源录屏与直播推流软件，支持 PipeWire 与硬件编码".into(),
            summary_en: "Industry-standard open-source screen recording and live streaming studio"
                .into(),
            category: MarketCategory::MediaCreative,
            origin: MarketOrigin::Flathub,
            homepage: "https://obsproject.com".into(),
            icon_hint: "obs".into(),
            icon_url: flathub_icon("com.obsproject.Studio"),
            tags: tags(&[
                "record", "stream", "video", "screen", "录屏", "直播", "推流",
            ]),
            methods: {
                let mut m = sys_all("obs-studio");
                m.push(flathub("com.obsproject.Studio"));
                m
            },
            detect_bin: Some("obs".into()),
            detect_flatpak: Some("com.obsproject.Studio".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "blender".into(),
            name: "Blender".into(),
            summary_zh: "开源全能 3D 建模、动画、渲染与视觉特效创作套件".into(),
            summary_en: "Free and open-source 3D creation suite for modeling, animation, and VFX"
                .into(),
            category: MarketCategory::MediaCreative,
            origin: MarketOrigin::Flathub,
            homepage: "https://www.blender.org".into(),
            icon_hint: "blender".into(),
            icon_url: flathub_icon("org.blender.Blender"),
            tags: tags(&[
                "3d",
                "modeling",
                "render",
                "animation",
                "建模",
                "渲染",
                "动画",
            ]),
            methods: {
                let mut m = sys_all("blender");
                m.push(flathub("org.blender.Blender"));
                m
            },
            detect_bin: Some("blender".into()),
            detect_flatpak: Some("org.blender.Blender".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "gimp".into(),
            name: "GIMP".into(),
            summary_zh: "功能强大的开源位图编辑与照片修图软件".into(),
            summary_en: "Powerful open-source raster image editor and photo retouching tool".into(),
            category: MarketCategory::MediaCreative,
            origin: MarketOrigin::Flathub,
            homepage: "https://www.gimp.org".into(),
            icon_hint: "gimp".into(),
            icon_url: flathub_icon("org.gimp.GIMP"),
            tags: tags(&[
                "image",
                "photo",
                "design",
                "photoshop",
                "修图",
                "设计",
                "图片",
            ]),
            methods: {
                let mut m = sys_all("gimp");
                m.push(flathub("org.gimp.GIMP"));
                m
            },
            detect_bin: Some("gimp".into()),
            detect_flatpak: Some("org.gimp.GIMP".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "kdenlive".into(),
            name: "Kdenlive".into(),
            summary_zh: "KDE 出品的开源多轨非线性视频剪辑软件".into(),
            summary_en: "Feature-rich open-source non-linear multi-track video editor by KDE"
                .into(),
            category: MarketCategory::MediaCreative,
            origin: MarketOrigin::Flathub,
            homepage: "https://kdenlive.org".into(),
            icon_hint: "kdenlive".into(),
            icon_url: flathub_icon("org.kde.kdenlive"),
            tags: tags(&["video", "editor", "cut", "kde", "剪辑", "视频编辑"]),
            methods: {
                let mut m = sys_all("kdenlive");
                m.push(flathub("org.kde.kdenlive"));
                m
            },
            detect_bin: Some("kdenlive".into()),
            detect_flatpak: Some("org.kde.kdenlive".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "spotify".into(),
            name: "Spotify".into(),
            summary_zh: "全球流行流媒体音乐与播客桌面客户端".into(),
            summary_en: "Popular desktop client for music streaming and podcasts".into(),
            category: MarketCategory::MediaCreative,
            origin: MarketOrigin::Flathub,
            homepage: "https://www.spotify.com".into(),
            icon_hint: "spotify".into(),
            icon_url: flathub_icon("com.spotify.Client"),
            tags: tags(&["music", "audio", "podcast", "streaming", "音乐", "播客"]),
            methods: vec![flathub("com.spotify.Client")],
            detect_bin: Some("spotify".into()),
            detect_flatpak: Some("com.spotify.Client".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "inkscape".into(),
            name: "Inkscape".into(),
            summary_zh: "专业开源 SVG 矢量图形设计与插画绘制工具".into(),
            summary_en: "Professional open-source vector graphics and SVG illustration editor"
                .into(),
            category: MarketCategory::MediaCreative,
            origin: MarketOrigin::Flathub,
            homepage: "https://inkscape.org".into(),
            icon_hint: "inkscape".into(),
            icon_url: flathub_icon("org.inkscape.Inkscape"),
            tags: tags(&[
                "vector",
                "svg",
                "design",
                "illustrator",
                "矢量",
                "设计",
                "绘图",
            ]),
            methods: {
                let mut m = sys_all("inkscape");
                m.push(flathub("org.inkscape.Inkscape"));
                m
            },
            detect_bin: Some("inkscape".into()),
            detect_flatpak: Some("org.inkscape.Inkscape".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "audacity".into(),
            name: "Audacity".into(),
            summary_zh: "经典开源多轨音频录制、降噪与剪辑工具".into(),
            summary_en: "Classic open-source multi-track audio recorder and editor".into(),
            category: MarketCategory::MediaCreative,
            origin: MarketOrigin::Flathub,
            homepage: "https://www.audacityteam.org".into(),
            icon_hint: "audacity".into(),
            icon_url: flathub_icon("org.audacityteam.Audacity"),
            tags: tags(&[
                "audio", "sound", "record", "podcast", "音频", "录音", "剪辑",
            ]),
            methods: {
                let mut m = sys_all("audacity");
                m.push(flathub("org.audacityteam.Audacity"));
                m
            },
            detect_bin: Some("audacity".into()),
            detect_flatpak: Some("org.audacityteam.Audacity".into()),
            stars: None,
            featured_rank: None,
        },
        // =====================================================================
        // 7. Gaming (4)
        // =====================================================================
        MarketApp {
            id: "steam".into(),
            name: "Steam".into(),
            summary_zh: "Valve 官方游戏平台，内置 Proton 兼容层畅玩大量 PC 游戏".into(),
            summary_en: "Valve's PC gaming platform with built-in Proton compatibility for Linux"
                .into(),
            category: MarketCategory::Gaming,
            origin: MarketOrigin::Flathub,
            homepage: "https://store.steampowered.com".into(),
            icon_hint: "steam".into(),
            icon_url: flathub_icon("com.valvesoftware.Steam"),
            tags: tags(&["game", "gaming", "proton", "valve", "游戏", "平台"]),
            methods: {
                let mut m = sys_all("steam");
                m.push(flathub("com.valvesoftware.Steam"));
                m
            },
            detect_bin: Some("steam".into()),
            detect_flatpak: Some("com.valvesoftware.Steam".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "heroic".into(),
            name: "Heroic Games Launcher".into(),
            summary_zh: "开源游戏启动器，统一管理 Epic、GOG 与 Amazon 游戏库".into(),
            summary_en: "Open-source launcher for Epic Games, GOG, and Amazon Games on Linux"
                .into(),
            category: MarketCategory::Gaming,
            origin: MarketOrigin::GitHub,
            homepage: "https://heroicgameslauncher.com".into(),
            icon_hint: "heroic".into(),
            icon_url: flathub_icon("com.heroicgameslauncher.hgl"),
            tags: tags(&["game", "epic", "gog", "launcher", "wine", "游戏", "启动器"]),
            methods: vec![
                flathub("com.heroicgameslauncher.hgl"),
                gh(
                    "Heroic-Games-Launcher",
                    "HeroicGamesLauncher",
                    Some("AppImage"),
                ),
            ],
            detect_bin: Some("heroic".into()),
            detect_flatpak: Some("com.heroicgameslauncher.hgl".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "lutris".into(),
            name: "Lutris".into(),
            summary_zh: "开源 Linux 游戏管理平台，聚合 Wine、模拟器与社区安装脚本".into(),
            summary_en: "Open-source Linux gaming manager for Wine, emulators, and native games"
                .into(),
            category: MarketCategory::Gaming,
            origin: MarketOrigin::Flathub,
            homepage: "https://lutris.net".into(),
            icon_hint: "lutris".into(),
            icon_url: flathub_icon("net.lutris.Lutris"),
            tags: tags(&["game", "wine", "emulator", "launcher", "游戏", "模拟器"]),
            methods: {
                let mut m = sys_all("lutris");
                m.push(flathub("net.lutris.Lutris"));
                m
            },
            detect_bin: Some("lutris".into()),
            detect_flatpak: Some("net.lutris.Lutris".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "prism-launcher".into(),
            name: "Prism Launcher".into(),
            summary_zh: "开源多实例 Minecraft 启动器，支持 Modrinth 与 CurseForge 模组管理".into(),
            summary_en:
                "Open-source custom Minecraft launcher with Modrinth and CurseForge support".into(),
            category: MarketCategory::Gaming,
            origin: MarketOrigin::GitHub,
            homepage: "https://prismlauncher.org".into(),
            icon_hint: "prism-launcher".into(),
            icon_url: flathub_icon("org.prismlauncher.PrismLauncher"),
            tags: tags(&[
                "minecraft",
                "game",
                "mods",
                "launcher",
                "我的世界",
                "游戏",
                "启动器",
            ]),
            methods: vec![
                flathub("org.prismlauncher.PrismLauncher"),
                gh("PrismLauncher", "PrismLauncher", Some("AppImage")),
            ],
            detect_bin: Some("prismlauncher".into()),
            detect_flatpak: Some("org.prismlauncher.PrismLauncher".into()),
            stars: None,
            featured_rank: None,
        },
        // =====================================================================
        // 8. SystemUtils (4)
        // =====================================================================
        MarketApp {
            id: "flameshot".into(),
            name: "Flameshot".into(),
            summary_zh: "功能强大的开源截图与标注工具，支持快捷键与贴图".into(),
            summary_en: "Powerful yet simple open-source screenshot and annotation tool".into(),
            category: MarketCategory::SystemUtils,
            origin: MarketOrigin::GitHub,
            homepage: "https://flameshot.org".into(),
            icon_hint: "flameshot".into(),
            icon_url: flathub_icon("org.flameshot.Flameshot"),
            tags: tags(&[
                "screenshot",
                "capture",
                "annotate",
                "utils",
                "截图",
                "标注",
                "工具",
            ]),
            methods: {
                let mut m = sys_all("flameshot");
                m.push(flathub("org.flameshot.Flameshot"));
                m.push(gh("flameshot-org", "flameshot", Some("AppImage")));
                m
            },
            detect_bin: Some("flameshot".into()),
            detect_flatpak: Some("org.flameshot.Flameshot".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "copyq".into(),
            name: "CopyQ".into(),
            summary_zh: "支持搜索、图片历史与脚本扩展的高级剪贴板管理器".into(),
            summary_en: "Advanced clipboard manager with searchable history, images, and scripting"
                .into(),
            category: MarketCategory::SystemUtils,
            origin: MarketOrigin::GitHub,
            homepage: "https://hluk.github.io/CopyQ".into(),
            icon_hint: "copyq".into(),
            icon_url: flathub_icon("com.github.hluk.copyq"),
            tags: tags(&["clipboard", "history", "utils", "剪贴板", "历史", "工具"]),
            methods: {
                let mut m = sys_all("copyq");
                m.push(flathub("com.github.hluk.copyq"));
                m.push(gh("hluk", "CopyQ", Some("AppImage")));
                m
            },
            detect_bin: Some("copyq".into()),
            detect_flatpak: Some("com.github.hluk.copyq".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "peazip".into(),
            name: "PeaZip".into(),
            summary_zh: "开源跨平台压缩与解压管理器，支持 7Z、ZIP、TAR、RAR 等 200+ 格式".into(),
            summary_en: "Open-source file archiver supporting 7Z, ZIP, TAR, RAR, and 200+ formats"
                .into(),
            category: MarketCategory::SystemUtils,
            origin: MarketOrigin::GitHub,
            homepage: "https://peazip.github.io".into(),
            icon_hint: "peazip".into(),
            icon_url: flathub_icon("io.github.peazip.PeaZip"),
            tags: tags(&["archive", "zip", "7z", "extract", "压缩", "解压", "工具"]),
            methods: vec![
                flathub("io.github.peazip.PeaZip"),
                gh("peazip", "PeaZip", None),
            ],
            detect_bin: Some("peazip".into()),
            detect_flatpak: Some("io.github.peazip.PeaZip".into()),
            stars: None,
            featured_rank: None,
        },
        MarketApp {
            id: "gparted".into(),
            name: "GParted".into(),
            summary_zh: "经典图形化磁盘分区管理工具，支持调整、克隆与格式化分区".into(),
            summary_en: "Graphical disk partition editor for resizing, copying, and formatting"
                .into(),
            category: MarketCategory::SystemUtils,
            origin: MarketOrigin::System,
            homepage: "https://gparted.org".into(),
            icon_hint: "gparted".into(),
            icon_url: favicon("gparted.org"),
            tags: tags(&[
                "disk",
                "partition",
                "storage",
                "system",
                "磁盘",
                "分区",
                "系统",
            ]),
            methods: sys_all("gparted"),
            detect_bin: Some("gparted".into()),
            detect_flatpak: None,
            stars: None,
            featured_rank: None,
        },
    ]
}

/// Filters `apps` by optional [`MarketCategory`] and case-insensitive substring
/// match across `name`, `id`, `summary_zh`, `summary_en`, and `tags`.
pub fn filter_curated_catalog(
    apps: &[MarketApp],
    category: Option<MarketCategory>,
    query: &str,
) -> Vec<MarketApp> {
    let needle = query.trim().to_lowercase();
    apps.iter()
        .filter(|app| category.is_none_or(|cat| app.category == cat))
        .filter(|app| {
            if needle.is_empty() {
                return true;
            }
            app.name.to_lowercase().contains(&needle)
                || app.id.to_lowercase().contains(&needle)
                || app.summary_zh.to_lowercase().contains(&needle)
                || app.summary_en.to_lowercase().contains(&needle)
                || app
                    .tags
                    .iter()
                    .any(|tag| tag.to_lowercase().contains(&needle))
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;

    #[test]
    fn curated_catalog_has_all_66_apps_across_all_8_categories_with_unique_ids() {
        let apps = curated_catalog();
        assert_eq!(
            apps.len(),
            67,
            "expected exactly 67 curated apps, got {}",
            apps.len()
        );

        let mut seen_ids = HashSet::new();
        let mut counts: HashMap<MarketCategory, usize> = HashMap::new();

        for app in &apps {
            assert!(
                seen_ids.insert(app.id.as_str()),
                "duplicate curated app id: {}",
                app.id
            );
            assert!(
                !app.summary_zh.is_empty(),
                "empty summary_zh for {}",
                app.id
            );
            assert!(
                !app.summary_en.is_empty(),
                "empty summary_en for {}",
                app.id
            );
            assert!(!app.homepage.is_empty(), "empty homepage for {}", app.id);
            assert!(!app.methods.is_empty(), "no install methods for {}", app.id);
            assert!(
                app.icon_url
                    .as_deref()
                    .is_some_and(|u| u.starts_with("https://")),
                "missing or invalid icon_url for {}",
                app.id
            );
            *counts.entry(app.category).or_insert(0) += 1;
        }

        for cat in MarketCategory::ALL {
            assert!(
                counts.get(&cat).copied().unwrap_or(0) > 0,
                "category {:?} has no apps",
                cat
            );
        }
        assert_eq!(counts.get(&MarketCategory::AiAgents), Some(&21));
        assert_eq!(counts.get(&MarketCategory::DevTools), Some(&10));
        assert_eq!(counts.get(&MarketCategory::BrowsersNet), Some(&8));
        assert_eq!(counts.get(&MarketCategory::Social), Some(&6));
        assert_eq!(counts.get(&MarketCategory::Productivity), Some(&6));
        assert_eq!(counts.get(&MarketCategory::MediaCreative), Some(&8));
        assert_eq!(counts.get(&MarketCategory::Gaming), Some(&4));
        assert_eq!(counts.get(&MarketCategory::SystemUtils), Some(&4));

        for required_id in [
            "antigravity",
            "antigravity-cli",
            "chatgpt",
            "openai-codex-desktop",
            "openai-codex",
            "windsurf",
            "lm-studio",
            "anything-llm",
            "goose-agent",
            "open-webui",
            "gpt4all",
            "lobechat",
        ] {
            assert!(
                apps.iter()
                    .any(|a| a.id == required_id && a.category == MarketCategory::AiAgents),
                "expected AiAgents app '{required_id}'"
            );
        }
    }

    #[test]
    fn bilingual_search_and_category_filter_work() {
        let apps = curated_catalog();

        // Chinese keyword search: 笔记 -> Obsidian, Logseq
        let notes = filter_curated_catalog(&apps, None, "笔记");
        let note_ids: Vec<&str> = notes.iter().map(|a| a.id.as_str()).collect();
        assert!(note_ids.contains(&"obsidian"));
        assert!(note_ids.contains(&"logseq"));

        // English keyword search (case-insensitive): AGENT -> Claude Code, Cursor, etc.
        let agents = filter_curated_catalog(&apps, Some(MarketCategory::AiAgents), "AGENT");
        assert!(agents.iter().any(|a| a.id == "claude-code"));
        assert!(agents.iter().any(|a| a.id == "cursor"));
        assert!(
            agents
                .iter()
                .all(|a| a.category == MarketCategory::AiAgents)
        );

        // Terminal search
        let terminals = filter_curated_catalog(&apps, Some(MarketCategory::DevTools), "terminal");
        assert!(terminals.iter().any(|a| a.id == "alacritty"));
        assert!(terminals.iter().any(|a| a.id == "wezterm"));

        // Browser search
        let browsers = filter_curated_catalog(&apps, None, "browser");
        assert!(browsers.iter().any(|a| a.id == "google-chrome"));
        assert!(browsers.iter().any(|a| a.id == "zen-browser"));
    }
}
