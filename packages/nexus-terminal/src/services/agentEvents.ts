export interface AgentToolCall {
  callId: string;
  tool: string;
  args: string;
  result?: string;
  success?: boolean;
}

export interface ToolCallEvent {
  call_id: string;
  tool: string;
  args: string;
}

export interface ToolResultEvent {
  call_id: string;
  result: string;
  success?: boolean;
}

export function recordToolCall(calls: AgentToolCall[], event: ToolCallEvent): AgentToolCall[] {
  if (calls.some(call => call.callId === event.call_id)) return calls;
  return [...calls, { callId: event.call_id, tool: event.tool, args: event.args }];
}

export function recordToolResult(calls: AgentToolCall[], event: ToolResultEvent): AgentToolCall[] {
  return calls.map(call => call.callId === event.call_id
    ? { ...call, result: event.result, success: event.success } : call);
}
