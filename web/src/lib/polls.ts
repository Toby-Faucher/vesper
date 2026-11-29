// Polls (feature polls): making one and voting. In the chat chunk; `poll_updated` itself is applied in chat.svelte.ts.
import { api } from './api';
import { applyChatMsg, chat } from './chat.svelte';
import type { Message } from './gen/Message';

const put = (m: Message, type: 'message_new' | 'message_updated') => (chat.state = applyChatMsg(chat.state, { type, message: m }));

/** Your vote on a poll: an option's index, or null to take it back. */
export const vote = async (id: number, option: number | null) =>
  put(await api<Message>('PUT', `/api/messages/${id}/vote`, { option }), 'message_updated');

/** A new poll in the room. */
export const sendPoll = async (roomId: number, question: string, options: string[]) =>
  put(await api<Message>('POST', `/api/rooms/${roomId}/messages`, { body: '', poll: { question, options } }), 'message_new');
