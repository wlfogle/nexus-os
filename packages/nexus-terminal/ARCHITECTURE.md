# 🏗️ NexusTerminal - Technical Architecture

## Current NexusOS model-routing integration (2026-11-23)
The canonical application is `packages/nexus-terminal` in the NexusOS monorepo.
Its model policy is now shared code at `core/ai/nexus-ai-routing`, consumed through
a Cargo path dependency. `src-tauri/src/model_router.rs` is the Terminal adapter,
not another independent model registry.

### Policy and transport
- The default shared crate is `no_std` + `alloc`, with no network or desktop dependencies.
- Its optional `ollama` feature supplies a host-side inventory adapter. It reads
  `/api/tags`, `/api/show`, and `/api/ps`; discovery never runs inference, loads a
  model, downloads weights, or manages an inference service.
- Installed capability metadata determines eligibility. Agent roles always require
  native tool support; embedding-only or completion-only models cannot become agents.
  Vision and embedding roles require their respective declared capabilities.
- Model names include exact installed tags. A missing tag is an error, not permission
  to substitute another size of the same family. Missing/malformed capabilities fail closed.
- Request intent uses deterministic task hints, not an extra classifier LLM. Routine
  tasks prefer a suitable resident model; cold fast requests prefer smaller models.
  Code/deep roles use model size as a capacity heuristic within the configured budget;
  this is not a measured ranking of reasoning quality.
- The default weight-file budget is 8 GiB. `NEXUS_AI_MAX_MODEL_BYTES` sets a positive
  byte limit. This bounds weight selection, not total VRAM usage or KV-cache memory.
- Metadata is cached for 60 seconds, residency for 5 seconds, and discovery failures
  for 5 seconds. Concurrent tabs share an endpoint-specific refresh. Capability
  discovery is limited to four simultaneous metadata requests and an eight-second deadline.

### Terminal execution
Both `agent_chat` and `agent_chat_stream` select at task submission. The selected
model stays fixed across the agent's tool loop. Code-analysis/autofix tools reuse
that task's model and endpoint rather than loading a second coding model.
The `**` prefix requests the deep role; it no longer assumes an installed 70B model.
Vision calls use the same policy and no longer forcibly unload the agent model
before and after every image request.

The frontend displays `agent-model` events scoped to the owning tab. Typing
completion is synchronous history lookup with no backend/model call. The explicit
`predict_command` API retains optional AI prediction via `useAi: true`; its default
is history-only. Full-page DOM mutation/layout scanning and per-token conversation
storage writes have been removed from the rendering path.

Operator model overrides remain available: `AGENT_MODEL`, `AGENT_TOOL_MODEL`,
`AGENT_CODE_MODEL`, `AGENT_ANALYSIS_MODEL`, `AGENT_DEEP_MODEL`, `AGENT_FAST_MODEL`,
`VISION_MODEL`, and `EMBED_MODEL`. `OLLAMA_MODEL` is the legacy chat override.
Overrides must satisfy the task's capabilities and weight budget. Text-only coding
overrides do not replace a tool coordinator. API-key presence alone no longer
activates cloud routing: the existing Anthropic path requires the explicit
`NEXUS_AI_PROVIDER=anthropic` setting. Its separate provider behavior is not proof
of local agent/runtime parity.

### Native NexusOS boundary
This refactor shares decision policy; it does not invent a host-accessible
`nexus.ai` HTTP endpoint or issue native microkernel syscalls from a Linux Tauri app.
`userspace/nexus-ai` remains a separate native IPC consumer and has not been wired
to this policy. `core/services/orchestrator.py` is a host-management API, not an
existing model-routing service. Native transport integration requires its own
verified implementation. Kernel/ring-3 and installer readiness are not established
by these desktop tests.

### Verification
The shared crate has offline policy/cache/fake-server tests and compiles without
default features. Its strict Clippy check passes. A metadata-only smoke test against
the installed local inventory selected `qwen3.5:4b` for fast work and `qwen3.5:9b`
for code/deep work; `/api/ps` remained empty. Frontend type-check, 60 Vitest tests,
Vite build, and Rust `cargo check --all-targets` pass. Existing unrelated Rust/CSS
warnings remain. This is not yet a rebuilt/installed desktop bundle or a live
agent-tool workflow verification.

## Earlier application design
The sections below contain earlier design sketches. They are not evidence that
every component or advertised integration has been implemented and verified.

## 🎯 Overview

NexusTerminal is built with a modern, scalable architecture designed to handle advanced AI capabilities, multi-tab terminal management, and future extensibility. The system is optimized for high-performance systems like yours (32-core i9, RTX 4080, 62.5GB RAM) to deliver unparalleled terminal experiences.

## 🔧 System Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                    NexusTerminal Frontend                   │
│                     (React + TypeScript)                   │
├─────────────────────────────────────────────────────────────┤
│  ┌─────────────────┐  ┌─────────────────┐  ┌──────────────┐ │
│  │   Terminal UI   │  │   AI Assistant  │  │  Tab Manager │ │
│  │   Components    │  │   Components    │  │  Components  │ │
│  └─────────────────┘  └─────────────────┘  └──────────────┘ │
│                                                             │
│  ┌─────────────────────────────────────────────────────────┐ │
│  │               Redux Toolkit Store                      │ │
│  │  ┌───────────┐ ┌──────────────┐ ┌─────────────────────┐ │ │
│  │  │ Terminal  │ │ AI Context   │ │ Performance Metrics │ │ │
│  │  │ Tabs      │ │ Management   │ │ & Optimization      │ │ │
│  │  └───────────┘ └──────────────┘ └─────────────────────┘ │ │
│  └─────────────────────────────────────────────────────────┘ │
└─────────────────────────────────────────────────────────────┘
                               │
                        Tauri IPC Bridge
                               │
┌─────────────────────────────────────────────────────────────┐
│                   NexusTerminal Backend                     │
│                      (Rust + Tauri)                        │
├─────────────────────────────────────────────────────────────┤
│  ┌─────────────────┐  ┌─────────────────┐  ┌──────────────┐ │
│  │   Terminal      │  │   AI Service    │  │  File System │ │
│  │   Process       │  │   Integration   │  │  Operations  │ │
│  │   Management    │  │   (Ollama)      │  │              │ │
│  └─────────────────┘  └─────────────────┘  └──────────────┘ │
│                                                             │
│  ┌─────────────────────────────────────────────────────────┐ │
│  │            System Resource Management                   │ │
│  │  ┌───────────┐ ┌──────────────┐ ┌─────────────────────┐ │ │
│  │  │ Memory    │ │ Process      │ │ Security &          │ │ │
│  │  │ Management│ │ Monitoring   │ │ Permissions         │ │ │
│  │  └───────────┘ └──────────────┘ └─────────────────────┘ │ │
│  └─────────────────────────────────────────────────────────┘ │
└─────────────────────────────────────────────────────────────┘
                               │
                      Local AI Models
                               │
┌─────────────────────────────────────────────────────────────┐
│                    Ollama AI Service                        │
│              (Local Model Hosting)                         │
├─────────────────────────────────────────────────────────────┤
│  CodeLlama 7B │ Qwen2.5-Coder │ Magicoder │ Custom Models  │
└─────────────────────────────────────────────────────────────┘
```

## 🖥️ Frontend Architecture (React + TypeScript)

### Component Hierarchy

```
App
├── TerminalTabManager
│   ├── TabBar
│   │   ├── TabItem (draggable, with AI indicators)
│   │   └── NewTabButton
│   ├── TerminalArea
│   │   ├── XTerminalComponent (per tab)
│   │   └── TerminalOverlay (AI suggestions)
│   └── AIAssistantPanel
│       ├── ConversationHistory
│       ├── MessageInput
│       └── SuggestionCards
├── NewTabModal
│   ├── ShellSelector
│   ├── DirectoryBrowser
│   └── EnvironmentConfig
└── PerformanceMonitor
    ├── ResourceMetrics
    └── OptimizationAlerts
```

### State Management (Redux Toolkit)

#### Terminal Tab Slice
```typescript
interface TerminalTabState {
  tabs: TerminalTab[];
  activeTabId: string | null;
  dragState: DragState | null;
  performanceMetrics: {
    tabSwitchTimes: number[];
    memoryUsage: Record<string, number>;
    lastOptimization: number;
  };
  aiContextGlobal: {
    sharedKnowledge: Record<string, any>;
    crossTabInsights: string[];
    projectAnalysis: Record<string, any>;
  };
}
```

#### Key Actions
- `createTab`: Creates new terminal tab with AI context
- `setActiveTab`: Switches tabs with performance tracking
- `addAIMessage`: Manages AI conversation history
- `addCommandToHistory`: Tracks commands for AI context
- `optimizeTabMemory`: Automatic memory cleanup

### Component Architecture Patterns

#### Custom Hooks
- `useTerminalManager`: Terminal lifecycle management
- `useAIAssistant`: AI conversation handling
- `useCommandAnalysis`: Real-time command parsing
- `usePerformanceMonitor`: System resource tracking

#### Error Boundaries
- Comprehensive error handling at component boundaries
- Graceful degradation when AI services are unavailable
- Recovery mechanisms for terminal connection issues

## 🦀 Backend Architecture (Rust + Tauri)

### Core Modules

```rust
src/
├── main.rs                 // Application entry point
├── commands/
│   ├── terminal.rs         // Terminal process management
│   ├── ai_service.rs       // AI integration commands
│   └── file_operations.rs  // File system operations
├── services/
│   ├── terminal_manager.rs // Terminal session management
│   ├── ai_client.rs        // Ollama client integration
│   └── performance.rs      // System monitoring
├── types/
│   ├── terminal.rs         // Terminal data structures
│   └── ai_context.rs       // AI context types
└── utils/
    ├── security.rs         // Command validation
    └── serialization.rs    // Context serialization
```

### Terminal Process Management

```rust
pub struct TerminalManager {
    sessions: HashMap<String, TerminalSession>,
    performance_monitor: Arc<Mutex<PerformanceMonitor>>,
}

impl TerminalManager {
    // Creates isolated terminal sessions per tab
    pub async fn create_session(&mut self, config: SessionConfig) -> Result<String>;
    
    // Manages command execution with security validation
    pub async fn execute_command(&self, session_id: &str, command: &str) -> Result<String>;
    
    // Monitors resource usage across sessions
    pub fn get_performance_metrics(&self) -> PerformanceMetrics;
}
```

### AI Service Integration

```rust
pub struct AIClient {
    ollama_client: reqwest::Client,
    base_url: String,
    model_config: ModelConfig,
}

impl AIClient {
    // Sends structured context to AI model
    pub async fn send_message(&self, context: AIContext) -> Result<String>;
    
    // Handles streaming responses for real-time interaction
    pub async fn stream_response(&self, prompt: &str) -> Result<ResponseStream>;
    
    // Manages model selection and configuration
    pub fn configure_model(&mut self, model: &str) -> Result<()>;
}
```

### Security & Performance

#### Command Validation
- Whitelist-based command filtering
- Environment variable sanitization
- Path traversal protection
- Resource limit enforcement

#### Performance Optimization
- Async/await for non-blocking operations
- Connection pooling for AI service requests
- Memory-mapped files for large data processing
- Efficient serialization with serde

## 🧠 AI Integration Layer

### Context Building System

```typescript
interface AIContext {
  recentCommands: string[];        // Last 20 commands
  workingFiles: string[];          // Recently accessed files
  errors: ErrorContext[];          // Last 5 errors with context
  suggestions: AISuggestion[];     // AI-generated suggestions
  learningContext: {
    shell: ShellType;
    workingDirectory: string;
    projectType: string;
    startTime: string;
  };
}
```

### Real-Time Analysis Pipeline

1. **Terminal Output Capture**: xterm.js data event handlers
2. **Pattern Recognition**: Regex-based command/error detection
3. **Context Enrichment**: Add file system and git information
4. **AI Prompt Generation**: Convert context to structured prompts
5. **Response Processing**: Parse AI responses for actions/suggestions
6. **UI Integration**: Display suggestions and update conversation

### AI Model Configuration

#### Optimized for High-Performance Systems
```json
{
  "model_config": {
    "context_length": 8192,
    "temperature": 0.7,
    "max_tokens": 2048,
    "streaming": true,
    "parallel_requests": 4
  },
  "hardware_optimization": {
    "gpu_acceleration": true,
    "cpu_threads": 16,
    "memory_limit": "8GB",
    "cache_size": "2GB"
  }
}
```

## 🚀 Performance Optimizations

### Frontend Optimizations

#### React Performance
- `React.memo` for expensive components
- `useMemo` and `useCallback` for expensive computations
- Virtual scrolling for long command history
- Debounced input handling for AI requests

#### Memory Management
- Component unmounting cleanup
- Event listener removal
- Terminal buffer size limits
- AI conversation history pruning

### Backend Optimizations

#### Rust Performance
- Zero-copy deserialization where possible
- Async I/O for all network operations
- Memory pools for frequently allocated objects
- SIMD optimizations for text processing

#### Resource Monitoring
```rust
pub struct PerformanceMonitor {
    memory_usage: AtomicU64,
    cpu_usage: AtomicF32,
    active_sessions: AtomicU32,
    last_cleanup: Mutex<Instant>,
}
```

## 🔮 Future Architecture Enhancements

### RAG System Integration

```
┌─────────────────────────────────────────────────────────────┐
│                    RAG Knowledge Layer                      │
├─────────────────────────────────────────────────────────────┤
│  ┌─────────────────┐  ┌─────────────────┐  ┌──────────────┐ │
│  │   Vector Store  │  │   Embeddings    │  │  Semantic    │ │
│  │   (ChromaDB)    │  │   Generator     │  │  Search      │ │
│  └─────────────────┘  └─────────────────┘  └──────────────┘ │
└─────────────────────────────────────────────────────────────┘
```

### Computer Vision Pipeline

```
┌─────────────────────────────────────────────────────────────┐
│               Computer Vision System                        │
├─────────────────────────────────────────────────────────────┤
│  ┌─────────────────┐  ┌─────────────────┐  ┌──────────────┐ │
│  │  Screen Capture │  │      OCR        │  │  Visual AI   │ │
│  │     System      │  │   Processing    │  │  Analysis    │ │
│  └─────────────────┘  └─────────────────┘  └──────────────┘ │
└─────────────────────────────────────────────────────────────┘
```

### Plugin Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                   Plugin Ecosystem                         │
├─────────────────────────────────────────────────────────────┤
│  ┌─────────────────┐  ┌─────────────────┐  ┌──────────────┐ │
│  │   Plugin API    │  │   Sandboxed     │  │  Extension   │ │
│  │   Framework     │  │   Execution     │  │  Marketplace │ │
│  └─────────────────┘  └─────────────────┘  └──────────────┘ │
└─────────────────────────────────────────────────────────────┘
```

## 🔧 Development Environment

### System Requirements (Optimized for Your Setup)
- **CPU**: 32-core i9-13900HX (excellent for parallel AI processing)
- **RAM**: 62.5GB (perfect for running multiple AI models)
- **GPU**: RTX 4080 (can be utilized for GPU-accelerated AI inference)
- **OS**: Garuda Linux (Arch-based, excellent for development)
- **DE**: KDE Plasma 6.3.2 (modern desktop environment)

### Build Configuration
```toml
[build]
target = "x86_64-unknown-linux-gnu"
rustflags = ["-C", "target-cpu=native", "-C", "opt-level=3"]

[profile.release]
opt-level = 3
lto = true
codegen-units = 1
panic = "abort"
```

### GPU Acceleration Integration
```rust
// Future: CUDA/OpenCL integration for AI inference
#[cfg(feature = "gpu-acceleration")]
mod gpu {
    use cudarc::driver::*;
    // GPU-accelerated AI inference implementation
}
```

## 📊 Monitoring & Analytics

### Real-Time Metrics Collection
- Terminal performance per tab
- AI response times and accuracy
- Memory usage patterns
- User interaction analytics
- System resource utilization

### Performance Dashboards
- Real-time system resource monitoring
- AI model performance metrics
- Terminal session analytics
- Error tracking and resolution rates

---

This architecture is designed to scale from single-user desktop applications to potentially distributed terminal systems, with your high-end hardware providing an excellent foundation for advanced AI capabilities and smooth performance.
