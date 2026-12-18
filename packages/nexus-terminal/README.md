# 🚀 NexusTerminal - The Revolutionary AI-Powered Terminal

**Current development (2026-12-17):** Nexus Terminal is a NexusOS component.
The canonical source is `packages/nexus-terminal` inside `nexus-os`. Model routing
uses the shared NexusOS capability policy at `core/ai/nexus-ai-routing`, not a
separate Terminal-only model registry. See [ARCHITECTURE.md](ARCHITECTURE.md) for
the implemented routing contract and [PROGRESS.md](PROGRESS.md) for measured
validation and remaining work. Earlier production-readiness claims below do not
establish that the full application is finished.

## Independent agent: optional user-provided cloud
Local Ollama remains the default. An API key alone never enables cloud inference,
and local errors never trigger a paid fallback. To select a compatible cloud
endpoint, launch the rebuilt desktop with these environment settings:
- `NEXUS_AI_PROVIDER=openai_compatible`
- `NEXUS_CLOUD_BASE_URL`: your provider's API base, including its version path
  (for example `https://provider.example/v1`). A full `/chat/completions` URL is
  also accepted. HTTPS is required except for loopback fixture/local gateways.
- `NEXUS_CLOUD_MODEL`: an exact model supporting streamed Chat Completions tools.
- `NEXUS_CLOUD_API_KEY`: optional Bearer credential, supplied privately through
  the launch environment—not a command-line argument or tracked config file.
- `NEXUS_CLOUD_MAX_REQUESTS`: default 8 per submitted task, configurable 1–200.
  All continuations and evidence corrections count toward this limit.
- `NEXUS_CLOUD_TOKEN_FIELD`: `max_tokens` by default; use
  `max_completion_tokens` if required by your model. `NEXUS_AGENT_MAX_TOKENS`
  bounds requested output (default 8192, allowed 256–32768).

Serialized cloud requests are capped at 512 KiB. These are request/input/output
limits, not a guaranteed monetary spending cap.

The endpoint is selected before local model discovery, so cloud agent chat does
not require a running Ollama coordinator. This sends conversation/project context
and tool results to the chosen provider; its billing and data policies apply.
There is no automatic cloud retry, redirect following, provider/model fallback,
model download or service setup.

Both agent entry points use the existing native action loop, core file/search/
Git/shell tools, approvals, Stop cancellation, bounded in-process history and
exact evidence receipts. Stream fragments are assembled before any action is
dispatched. The legacy `analyze_code`/`autofix_code` Ollama delegation tools are
not offered in cloud sessions: use the same agent's file/edit/verification tools
instead of silently invoking another inference backend. Vision tools still
require their separately configured local vision backend.

Credentials stay in sensitive HTTP headers, not request JSON or serialized
settings. Raw cloud request/response diagnostics are disabled, and captured
command subprocesses do not inherit `NEXUS_CLOUD_API_KEY`. This is not a sandbox
against arbitrary approved shell commands or explicit reads of secret files.
History remains in-process, not new cross-restart persistence.

Offline fixtures cover fragmented UTF-8/SSE, interleaved calls, result IDs,
history, denial, cancellation, request limits, exact receipts and HTTP failures.
No paid endpoint has been called or certified. This adapter supports standard
Chat Completions SSE, not the Responses API or provider-specific reasoning
payloads. The older Anthropic and `>` Open WebUI text-only paths are separate,
not upgraded or certified by this adapter. This does not establish full agent
parity or completion of Nexus Terminal.

## Single-tab editor and assistant test task
Run `npm run test:workflow:fixture` to check the task/verifier itself (offline).
Run `npm run workflow:prepare` to create a private disposable project and receive
its editor inputs as JSON. The project deliberately contains incorrect addition
and three checks; the failing `.py.in` templates are not ordinary discovered tests.

Build the desktop with `npm run tauri:build:debug -- --no-bundle`. Launch a separate
test profile with `npm run workflow:launch -- TASK_DIRECTORY --binary BINARY_PATH`,
using the concrete task directory and executable returned by preparation/build.
The launcher isolates HOME and XDG data, does not inherit cloud credentials, and
uses local Ollama at `127.0.0.1:11434`. It does not install models or services.

In that one test window:
1. Enter `shell_editor_input` from `task.json`, press Enter, and observe the failing checks.
2. Enter `assistant_editor_input`, or use the failure banner's Fix action.
3. Approve only the edit to the fixture's `calculator.py` and its displayed test command.
4. Observe the assistant's explanation and enter `follow_up_editor_input` in the same editor.
5. Run `npm run workflow:verify -- TASK_DIRECTORY` (conversation checks are required by default).

The verifier checks unchanged tests/rules, permitted calculator syntax, all three
results, recorded UI tool summaries, and follow-up claim fidelity. It executes a
validated copy of the tiny fixture, not arbitrary changed code. Saved-conversation
checks currently support the Linux WebKit profile layout. They are not a signed
action audit or proof of every editor/approval interaction; the JSON report keeps
that distinction explicit. An inaccurate quoted workflow marker fails the
conversation gate even when the repaired Python tests pass.

Verification recall now cites client-owned command receipts, which expand to the
captured command, cwd, exit status and output rather than asking the model to
retype opaque identifiers. Unsupported quoted identifiers are rejected. A
context-only follow-up cannot call tools; if its native command receipts are no
longer retained, Nexus reports the evidence as unavailable instead of guessing.

Evidence and the project remain in the returned task directory for inspection.
To stop only the recorded test process, use
`python3 scripts/assistant_workflow.py stop TASK_DIRECTORY`.

> **🎉 NOW IN BETA! The Ultimate Intelligent Terminal Experience**  
> A groundbreaking terminal that seamlessly integrates AI intelligence, advanced terminal features, and cutting-edge computer vision. Built with Tauri, Rust, and React - this is terminal computing reimagined for the AI age.

**🔥 Version 1.0.0-beta.1 - Production-Ready Vision AI Terminal**

## 🎊 **BETA LAUNCH ANNOUNCEMENT** 

**NexusTerminal has officially entered BETA!** This marks a major milestone - we're now production-ready with groundbreaking AI capabilities that surpass existing terminals.

### 🚀 **What Makes This Beta Special:**
- **First terminal with true Vision AI** - LLaVA:7b can actually "see" your screen
- **Smart command routing** - AI automatically knows when you want shell vs conversation
- **RAG-powered intelligence** - AI understands your codebase context
- **Zero security vulnerabilities** - Production-grade security posture
- **35+ AI models available** - Choose the perfect model for your task

### 💪 **Beta Ready Features:**
- ✅ **Stable Architecture**: Tauri 2.8 + React 18.3 + Rust backend
- ✅ **AI-First Terminal**: Vision AI as the default experience
- ✅ **Advanced Services**: 11 core services powering intelligent features
- ✅ **Cross-Platform**: Linux, macOS, Windows support via Tauri
- ✅ **Developer Experience**: 2.15s builds, hot reload, TypeScript

### 🎯 **Perfect for Beta Testers Who:**
- Want cutting-edge AI terminal capabilities
- Need vision-enabled command assistance 
- Are working on complex development projects
- Want to be part of the terminal revolution

**Join the Beta today and experience the future of terminal computing!**

## ✨ Revolutionary Features

### 🧠 **Advanced AI Core**
- **Per-Tab AI Agents**: Individual AI assistants for each terminal tab with persistent context
- **Real-Time Command Analysis**: Live parsing and AI suggestions as you type
- **Contextual Error Resolution**: Instant error analysis with actionable fixes
- **Intelligent Auto-Completion**: ML-powered command prediction based on patterns
- **Proactive AI Assistance**: AI suggests optimizations and next steps automatically
- **Code Generation & Analysis**: Generate scripts, analyze code, and provide insights

### 📊 **RAG-Powered Intelligence** 🆕
- **Vector-Based Knowledge Search**: Semantic search across your entire codebase
- **Dynamic Context Retrieval**: AI pulls relevant information from your project history
- **Cross-Reference Analysis**: Understands relationships between files and commands
- **Documentation Integration**: AI accesses and references project documentation
- **Learning from History**: Builds knowledge from your command patterns and decisions

### 👁️ **Computer Vision & Screen Understanding** 🆕
- **Screen Capture Analysis**: AI can 'see' what you're looking at on screen
- **Visual Context Understanding**: Interprets UI elements, code, and terminal output visually
- **OCR Integration**: Reads text from anywhere on screen for context
- **Multi-Modal AI**: Combines visual and textual understanding for better assistance
- **Smart Screenshot Analysis**: AI analyzes screenshots and provides relevant help

### 🎛️ **Advanced Terminal Management**
- **Intelligent Tab System**: Smart tab management with drag & drop reordering
- **Per-Tab Sessions**: Isolated shell environments with individual AI contexts
- **Dynamic Workspace Detection**: Auto-configures based on project type
- **Performance Monitoring**: Real-time resource tracking and optimization
- **Memory Management**: Intelligent cleanup and context optimization
- **Keyboard Shortcuts**: Full keyboard navigation and tab switching

### 🔍 **Smart Analysis & Prediction**
- **Command Flow Visualization**: Interactive graphs of command relationships
- **Performance Analytics**: Track command execution times and bottlenecks
- **Security Scanning**: Real-time vulnerability detection as you work
- **Dependency Analysis**: Understand project dependencies and impacts
- **Git Time Travel**: Visualize how commands affect different git states
- **Predictive Suggestions**: AI predicts your next likely commands

### 🎨 **Modern User Experience**
- **Adaptive UI**: Interface changes based on context and task type
- **Smart Themes**: AI-powered themes that adapt to time and content
- **Visual Command Blocks**: Clean, structured output with syntax highlighting
- **Interactive Elements**: Clickable commands, files, and suggestions
- **Responsive Design**: Scales beautifully across different screen sizes
- **Accessibility**: Full keyboard navigation and screen reader support

## 🏗️ Architecture

### **Frontend** (React + TypeScript)
- Modern, responsive UI with React hooks
- Terminal emulator using xterm.js
- Real-time AI chat interface
- Command palette and shortcuts
- Customizable workspace layouts

### **Backend** (Rust + Tauri)
- High-performance terminal process management
- AI model integration with Ollama
- Secure command execution with safety filters
- File system operations and git integration
- Cross-platform desktop app framework

### **AI Layer**
- Local model hosting with Ollama
- Context-aware prompt engineering
- Command history analysis
- Code understanding and generation
- Multi-agent collaboration system

## 🚀 Quick Start

### Prerequisites
- Node.js 18+ and npm
- Rust 1.70+
- Git
- Ollama (for AI features)

### Installation
```bash
# Clone the repository
git clone https://github.com/wlfogle/nexus-terminal.git
cd nexus-terminal

# Install dependencies
npm install

# Install Rust dependencies
cargo install tauri-cli

# Start development server
npm run tauri dev
```

### AI Setup
```bash
# Install Ollama
curl -fsSL https://ollama.ai/install.sh | sh

# Pull recommended models
ollama pull codellama:7b
ollama pull qwen3.5:9b
ollama pull magicoder:7b
```

## 🎯 Development Status - 🚀 **BETA RELEASE**

### ✅ **CORE PLATFORM - PRODUCTION READY**
- [x] Advanced terminal emulator with xterm.js
- [x] Robust Tauri app architecture (Rust + React)
- [x] Real-time command execution and output handling
- [x] Modern React 18.3 + TypeScript UI
- [x] Tab-based terminal management system
- [x] Drag & drop tab reordering
- [x] Full keyboard shortcuts and navigation
- [x] Zero security vulnerabilities
- [x] Optimized build system (2.15s builds)

### 🤖 **AI INTELLIGENCE - PRODUCTION READY**
- [x] Full Ollama integration (35+ models)
- [x] **LLaVA:7b Vision AI as default model**
- [x] Per-tab AI assistants with persistent context
- [x] **Smart command routing** (shell vs AI detection)
- [x] Real-time command analysis and suggestions
- [x] Intelligent error analysis and fixes
- [x] Proactive AI assistance based on terminal output
- [x] AI conversation history per tab
- [x] Context-aware command completion

### 🧠 **ADVANCED AI FEATURES - PRODUCTION READY**
- [x] **RAG System**: Vector embeddings and semantic search
- [x] **Computer Vision**: Screen capture, OCR, and visual understanding
- [x] **Multi-modal AI**: Text + Vision combined intelligence
- [x] **Context Retrieval**: Dynamic information gathering
- [x] **Real-time Analysis**: Live command parsing and optimization
- [x] **Cross-tab Intelligence**: AI context sharing between terminals
- [x] **11 Core Services**: Command routing, vision, RAG, health monitoring

### 🔮 **FUTURE ENHANCEMENTS** (Post-Beta)
- [ ] **Advanced Git Integration**: Visual branch management and time travel
- [ ] **Security Scanner**: Real-time vulnerability detection
- [ ] **Command Flow Visualization**: Interactive dependency graphs
- [ ] **Plugin Ecosystem**: Extensible architecture with marketplace
- [ ] **Collaborative Features**: Terminal sharing and team integration
- [ ] **Workflow Automation**: Visual workflow builder and macros
- [ ] **Advanced Analytics**: Performance insights and optimization
- [ ] **Cloud Integration**: Sync and backup capabilities

### 🎉 **BETA STATUS: READY FOR PRODUCTION TESTING**
- ✅ All core features implemented and stable
- ✅ Zero security vulnerabilities  
- ✅ Vision AI capabilities surpass existing terminals
- ✅ Production-grade architecture and build system
- ✅ Ready for real-world usage and feedback

## 💡 Inspiration & Integration

This project combines ideas from amazing projects in the AI/terminal space:
- **Warp Terminal**: Modern terminal UX and blocks-based output
- **Repomix**: Repository-to-AI context feeding
- **Charm Crush**: AI coding agents in terminal
- **LocalGPT**: Privacy-first local AI chat
- **Open Interpreter**: AI code execution capabilities

## 🤝 Contributing

We welcome contributions! Please see [CONTRIBUTING.md](CONTRIBUTING.md) for guidelines.

## 📄 License

AGPL-3.0-only, as declared by the canonical npm and Rust manifests. Preserve
the included license and upstream notices.

## 🙏 Acknowledgments

- Tauri team for the amazing desktop app framework
- Ollama for local AI model hosting
- xterm.js for terminal emulation
- React team for the reactive framework
- The entire open source community

---

**Made with ❤️ and 🤖 AI**

*The future of terminal computing is here.*
