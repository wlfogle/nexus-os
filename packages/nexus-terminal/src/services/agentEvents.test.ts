import { describe, expect, it } from 'vitest';
import { recordToolCall, recordToolResult, type AgentToolCall } from './agentEvents';

describe('agent action/result identity', () => {
  it('correlates repeated tool names by ID even when results arrive out of order', () => {
    let calls: AgentToolCall[] = [];
    calls = recordToolCall(calls, { call_id: 'one', tool: 'read_file', args: 'a' });
    calls = recordToolCall(calls, { call_id: 'two', tool: 'read_file', args: 'b' });
    calls = recordToolResult(calls, { call_id: 'two', result: 'second file' });
    calls = recordToolResult(calls, { call_id: 'one', result: 'first file' });
    expect(calls.map(call => call.result)).toEqual(['first file', 'second file']);
  });
  it('does not duplicate replayed calls or mutate previous UI snapshots', () => {
    const calls = recordToolCall([], { call_id: 'one', tool: 'read_file', args: 'a' });
    expect(recordToolCall(calls, { call_id: 'one', tool: 'read_file', args: 'a' })).toHaveLength(1);
    const updated = recordToolResult(calls, { call_id: 'one', result: 'result' });
    expect(calls[0].result).toBeUndefined();
    expect(updated[0].result).toBe('result');
  });
  it('does not attach unknown results to the last tool with the same name', () => {
    const calls = recordToolCall([], { call_id: 'one', tool: 'read_file', args: 'a' });
    expect(recordToolResult(calls, { call_id: 'unknown', result: 'wrong' })).toEqual(calls);
  });
});
