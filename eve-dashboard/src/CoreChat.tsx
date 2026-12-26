/**
 * Onglet Chat Core shadow (étape 5) + section Chat iPhone : historique importé v5 + messages
 * shadow, pagination before_id, envoi/édition/suppression douce par
 * l'auteur (mathieux), typing/présence/lecture, pièces jointes API.
 * Étiqueté shadow partout : le chat v5 prod (autre onglet) reste la source
 * de production, rien n'est écrit vers la v5, bascule à l'étape 9.
 * Déconnecté : les envois restent en file avec leurs ids stables et sont
 * renvoyés tels quels à la reconnexion (Core déduplique, aucun doublon).
 */
import { useEffect, useRef, useState } from "react";
import { Download, Paperclip, Pencil, Send, Trash2, X } from "lucide-react";
import {
	chatAuthorLabel,
	chatErrorLabel,
	fetchChatAttachmentBlob,
	fetchOlderChatMessages,
	getCoreChatState,
	mergeChatMessages,
	newChatId,
	sendCoreChatCommand,
	subscribeCoreChat,
	uploadChatAttachment,
	type CoreChatAttachment,
	type CoreChatMessage,
	type CoreChatState,
} from "./lib/eve-core-chat";

interface PendingMessage {
	id: string;
	commandId: string;
	text: string;
	attachmentIds: string[];
	queued: boolean;
}

const fmtTime = (iso: string): string => {
	const date = new Date(iso);
	if (Number.isNaN(date.getTime())) return iso;
	return date.toLocaleString("fr-FR", {
		timeZone: "Europe/Paris",
		day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit",
	});
};
const fmtSize = (bytes: number): string =>
	bytes >= 1024 * 1024
		? `${(bytes / 1024 ** 2).toLocaleString("fr-FR", { maximumFractionDigits: 1 })} Mio`
		: `${Math.max(1, Math.round(bytes / 1024))} Kio`;

function AttachmentView({ attachment }: { attachment: CoreChatAttachment }) {
	const [url, setUrl] = useState<string | null>(null);
	const [error, setError] = useState<string | null>(null);
	const isImage = attachment.content_type.startsWith("image/");
	const isAudio = attachment.content_type.startsWith("audio/");
	useEffect(() => {
		if (!isImage && !isAudio) return;
		let alive = true;
		let objectUrl: string | null = null;
		fetchChatAttachmentBlob(attachment.file_id)
			.then((blob) => {
				if (!alive) return;
				objectUrl = URL.createObjectURL(blob);
				setUrl(objectUrl);
			})
			.catch((e: unknown) => {
				if (alive) setError(e instanceof Error ? e.message : String(e));
			});
		return () => {
			alive = false;
			if (objectUrl) URL.revokeObjectURL(objectUrl);
		};
	}, [attachment.file_id, isImage, isAudio]);

	const open = () => {
		fetchChatAttachmentBlob(attachment.file_id)
			.then((blob) => {
				const objectUrl = URL.createObjectURL(blob);
				const a = document.createElement("a");
				a.href = objectUrl;
				a.download = attachment.filename;
				a.click();
				window.setTimeout(() => URL.revokeObjectURL(objectUrl), 4000);
			})
			.catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)));
	};

	return (
		<div className="core-chat-attachment" data-testid="core-chat-attachment">
			{isImage && url && <img src={url} alt={attachment.filename} />}
			{isAudio && url && <audio controls src={url} aria-label={attachment.filename} />}
			<button type="button" className="btn btn-ghost btn-small" onClick={open}>
				<Download size={14} aria-hidden="true" /> {attachment.filename} ({fmtSize(attachment.size)})
			</button>
			{error && <span className="muted small">pièce jointe illisible : {error}</span>}
		</div>
	);
}

/** iphone : composer texte seul (envoi/édition/suppression douce de ses
 * messages), pièces jointes réservées au PC, autres sections lecture seule. */
export function CoreChat({ iphone = false }: { iphone?: boolean } = {}) {
	const [state, setState] = useState<CoreChatState>(() => getCoreChatState());
	const [older, setOlder] = useState<CoreChatMessage[]>([]);
	const [hasMore, setHasMore] = useState<boolean | null>(null);
	const [loadingOlder, setLoadingOlder] = useState(false);
	const [draft, setDraft] = useState("");
	const [pending, setPending] = useState<PendingMessage[]>([]);
	const [attached, setAttached] = useState<CoreChatAttachment[]>([]);
	const [uploading, setUploading] = useState(false);
	const [editingId, setEditingId] = useState<string | null>(null);
	const [editText, setEditText] = useState("");
	const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
	const [notice, setNotice] = useState<string | null>(null);
	const [now, setNow] = useState(() => Date.now());
	const listRef = useRef<HTMLDivElement>(null);
	const fileRef = useRef<HTMLInputElement>(null);
	const prevConnected = useRef(false);
	const prevCount = useRef(0);
	const lastTypingSent = useRef(0);
	const typingStop = useRef<number>(0);
	const lastReadSent = useRef<string | null>(null);
	const scrollAdjust = useRef<{ height: number; top: number } | null>(null);
	// Collé au bas tant que l'utilisateur y est : nouveau message = scroll
	// seulement si déjà en bas (ou message propre), jamais si remonté.
	const stickToBottom = useRef(true);

	useEffect(() => subscribeCoreChat(setState), []);
	useEffect(() => {
		const timer = window.setInterval(() => setNow(Date.now()), 1000);
		return () => window.clearInterval(timer);
	}, []);

	const messages = mergeChatMessages(older, state.messages);
	const eveTyping = Boolean(
		state.typingByAuthor.eve?.typing && now - state.typingByAuthor.eve.at < 4000,
	);
	const eveOnline = state.presence.some((p) => p.author === "eve" && p.online);
	const lastMessage = messages[messages.length - 1];

	// Confirmation des envois : le message serveur (même id stable) remplace
	// l'écho en attente, jamais de doublon affiché.
	useEffect(() => {
		setPending((list) => list.filter((p) => !state.messages.some((m) => m.id === p.id)));
	}, [state.messages]);

	// Reconnexion : renvoi des envois en file avec les mêmes ids de message
	// et de commande ; Core répond duplicate/replayed si déjà reçu.
	useEffect(() => {
		const was = prevConnected.current;
		prevConnected.current = state.connected;
		if (!state.connected || was) return;
		setPending((list) =>
			list.map((p) => ({
				...p,
				queued: !sendCoreChatCommand(
					"chat.post",
					{ channel: "main", id: p.id, text: p.text, attachment_ids: p.attachmentIds },
					p.commandId,
				),
			})),
		);
	}, [state.connected]);

	// Accusé de lecture : dernier message vu dans l'onglet shadow.
	useEffect(() => {
		if (!state.connected || !state.snapshotReceived || !lastMessage) return;
		if (lastReadSent.current === lastMessage.id) return;
		lastReadSent.current = lastMessage.id;
		sendCoreChatCommand(
			"chat.read",
			{ channel: "main", up_to_message_id: lastMessage.id },
			newChatId("chatcmd"),
		);
	}, [state.connected, state.snapshotReceived, lastMessage]);

	// Défilement : bas au snapshot et aux nouveaux messages si déjà en bas
	// (ou message propre) ; position conservée après pagination ancienne.
	useEffect(() => {
		const el = listRef.current;
		if (!el) return;
		if (scrollAdjust.current) {
			el.scrollTop = el.scrollHeight - scrollAdjust.current.height + scrollAdjust.current.top;
			scrollAdjust.current = null;
			return;
		}
		if (messages.length > prevCount.current) {
			if (prevCount.current === 0 || stickToBottom.current || lastMessage?.author === "mathieux") {
				el.scrollTo({ top: el.scrollHeight });
				stickToBottom.current = true;
			}
		} else if (eveTyping && stickToBottom.current) {
			el.scrollTo({ top: el.scrollHeight });
		}
		prevCount.current = messages.length;
	}, [messages.length, lastMessage?.author, eveTyping]);

	// Envoi propre : l'écho en attente ramène toujours en bas.
	useEffect(() => {
		const el = listRef.current;
		if (!el || pending.length === 0) return;
		el.scrollTo({ top: el.scrollHeight });
		stickToBottom.current = true;
	}, [pending.length]);

	// Clavier iOS : le visual viewport retrecit, la liste aussi ; si colle
	// en bas, les derniers messages restent visibles sur le composer.
	useEffect(() => {
		if (!iphone) return;
		const vv = window.visualViewport;
		if (!vv) return;
		const onResize = () => {
			if (!stickToBottom.current) return;
			requestAnimationFrame(() => {
				const el = listRef.current;
				if (el) el.scrollTo({ top: el.scrollHeight });
			});
		};
		vv.addEventListener("resize", onResize);
		return () => vv.removeEventListener("resize", onResize);
	}, [iphone]);

	const sendTyping = (typing: boolean) => {
		sendCoreChatCommand("chat.typing", { channel: "main", typing }, newChatId("chatcmd"));
	};
	const onDraftChange = (value: string) => {
		setDraft(value);
		const t = Date.now();
		if (value && t - lastTypingSent.current > 2500) {
			lastTypingSent.current = t;
			sendTyping(true);
		}
		window.clearTimeout(typingStop.current);
		typingStop.current = window.setTimeout(() => sendTyping(false), 3000);
	};

	const send = () => {
		const text = draft.trim();
		if (!text && attached.length === 0) return;
		const item: PendingMessage = {
			id: newChatId("msg"),
			commandId: newChatId("chatcmd"),
			text: text || "(pièce jointe)",
			attachmentIds: attached.map((a) => a.file_id),
			queued: false,
		};
		item.queued = !sendCoreChatCommand(
			"chat.post",
			{ channel: "main", id: item.id, text: item.text, attachment_ids: item.attachmentIds },
			item.commandId,
		);
		setPending((list) => [...list, item]);
		setDraft("");
		setAttached([]);
		setNotice(item.queued ? "Déconnecté de Core : message en file, renvoi automatique à la reconnexion (même id, sans doublon)." : null);
		sendTyping(false);
	};

	const retryPending = (item: PendingMessage) => {
		const sent = sendCoreChatCommand(
			"chat.post",
			{ channel: "main", id: item.id, text: item.text, attachment_ids: item.attachmentIds },
			item.commandId,
		);
		setPending((list) => list.map((p) => (p.id === item.id ? { ...p, queued: !sent } : p)));
		setNotice(sent ? null : "Toujours déconnecté de Core : le message reste en file avec le même id.");
	};

	const saveEdit = (message: CoreChatMessage) => {
		const text = editText.trim();
		if (!text) return;
		const sent = sendCoreChatCommand(
			"chat.edit",
			{ message_id: message.id, text },
			newChatId("chatcmd"),
		);
		if (sent) {
			setEditingId(null);
			setNotice(null);
		} else {
			setNotice("Déconnecté de Core : édition non envoyée, réessaie après reconnexion.");
		}
	};

	const deleteMessage = (message: CoreChatMessage) => {
		const sent = sendCoreChatCommand(
			"chat.delete",
			{ message_id: message.id },
			newChatId("chatcmd"),
		);
		setConfirmDeleteId(null);
		setNotice(sent ? null : "Déconnecté de Core : suppression non envoyée.");
	};

	const loadOlder = () => {
		const oldest = messages[0];
		if (!oldest || loadingOlder) return;
		const el = listRef.current;
		if (el) scrollAdjust.current = { height: el.scrollHeight, top: el.scrollTop };
		setLoadingOlder(true);
		fetchOlderChatMessages(oldest.id, 100)
			.then((page) => {
				setOlder((list) => mergeChatMessages(list, page.messages));
				setHasMore(page.messages.length >= 100);
				setNotice(page.messages.length === 0 ? "Début de l'historique atteint." : null);
			})
			.catch((e: unknown) => {
				scrollAdjust.current = null;
				setNotice(`Historique ancien illisible : ${e instanceof Error ? e.message : String(e)}`);
			})
			.finally(() => setLoadingOlder(false));
	};

	const onFiles = (files: FileList | null) => {
		if (!files?.length) return;
		const selected = [...files].slice(0, 5 - attached.length);
		setUploading(true);
		(async () => {
			for (const file of selected) {
				try {
					const meta = await uploadChatAttachment(file);
					setAttached((list) => [...list, meta].slice(0, 5));
					setNotice(null);
				} catch (e: unknown) {
					setNotice(`Pièce jointe refusée (${file.name}) : ${e instanceof Error ? e.message : String(e)}`);
				}
			}
		})().finally(() => {
			setUploading(false);
			if (fileRef.current) fileRef.current.value = "";
		});
	};

	const canLoadOlder = hasMore !== false && state.counts.total > messages.length;
	const statusLabel = !state.connected
		? "Core déconnecté"
		: state.snapshotReceived
			? "Core connecté · snapshot reçu"
			: "Core connecté · snapshot en attente";

	return (
		<div className="core-chat" data-testid="core-chat-pane">
			<div className="core-chat-banner" role="status">
				<strong>{iphone ? "Chat Eve" : "Core shadow"}</strong>
				<span className="muted small">
					{iphone ? `${statusLabel} · Eve ${eveOnline ? "en ligne" : "hors ligne"} · ${state.counts.total} messages` : <>
					{statusLabel} · v5 prod inchangée (autre onglet), bascule étape 9 ·{" "}
					{state.counts.total} messages ({state.counts.imported} importés v5,{" "}
					{state.counts.core_shadow} shadow, {state.counts.deleted} supprimés) ·{" "}
					Eve {eveOnline ? "en ligne" : "hors ligne"}
					{lastMessage && state.reads["agent-vm"] === lastMessage.id ? " · Eve a lu jusqu'au dernier message" : ""}
					</>}
				</span>
			</div>
			{!state.connected && (
				<p className="core-chat-alert" role="alert">
					Déconnecté de Core : l'historique affiché peut être périmé, les envois partent en file et seront renvoyés sans doublon.
				</p>
			)}
			{state.lastError && <p className="core-chat-alert" role="alert">{chatErrorLabel(state.lastError)}</p>}
			{notice && <p className="core-chat-notice" role="status">{notice}</p>}
			<div className="chat-list core-chat-list" role="log" aria-live="polite" aria-label="Messages du chat Core shadow" ref={listRef} onScroll={(e) => { const el = e.currentTarget; stickToBottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80; }} data-testid="core-chat-list">
				{canLoadOlder && (
					<button type="button" className="btn btn-ghost btn-small core-chat-older" onClick={loadOlder} disabled={loadingOlder} data-testid="core-chat-older">
						{loadingOlder ? "Chargement…" : `Charger plus ancien (${messages.length}/${state.counts.total})`}
					</button>
				)}
				{state.snapshotReceived && messages.length === 0 && (
					<p className="muted small">Aucun message dans le canal shadow pour l'instant.</p>
				)}
				{!state.snapshotReceived && (
					<p className="muted small">En attente du snapshot Core (100 derniers messages)…</p>
				)}
				{messages.map((m) => (
					<div
						key={m.id}
						className={`msg msg-${m.author === "eve" ? "eve" : "user"}`}
						data-testid="core-chat-message"
						data-message-id={m.id}
						data-author={m.author}
						data-source={m.source}
					>
						<p className="msg-meta">
							<strong>{chatAuthorLabel(m.author)}</strong>{" "}
							<span className="muted num">{fmtTime(m.created_at)}</span>
							<span className="muted small"> · {m.source === "v5-import" ? "importé v5" : "shadow"}</span>
							{m.edited_at && !m.deleted ? <span className="muted small"> · modifié</span> : null}
						</p>
						{m.deleted ? (
							<p className="muted"><em>Message supprimé</em></p>
						) : editingId === m.id ? (
							<div className="core-chat-edit">
								<label className="sr-only" htmlFor={`core-chat-edit-${m.id}`}>Modifier le message</label>
								<textarea
									id={`core-chat-edit-${m.id}`}
									value={editText}
									maxLength={8000}
									rows={3}
									onChange={(e) => setEditText(e.target.value)}
									data-testid="core-chat-edit-input"
								/>
								<div className="core-chat-actions">
									<button type="button" className="btn btn-accent btn-small" onClick={() => saveEdit(m)} disabled={!editText.trim()} data-testid="core-chat-edit-save">Enregistrer</button>
									<button type="button" className="btn btn-ghost btn-small" onClick={() => setEditingId(null)}>Annuler</button>
								</div>
							</div>
						) : (
							<p>{m.text}</p>
						)}
						{!m.deleted && m.attachments.map((a) => (
							<AttachmentView key={a.file_id} attachment={a} />
						))}
						{m.author === "mathieux" && !m.deleted && editingId !== m.id && (
							<div className="core-chat-actions">
								<button
									type="button" className="btn btn-ghost btn-small"
									onClick={() => { setEditingId(m.id); setEditText(m.text); }}
									aria-label={`Modifier le message ${m.id}`}
									data-testid="core-chat-edit"
								>
									<Pencil size={13} aria-hidden="true" /> Modifier
								</button>
								{confirmDeleteId === m.id ? (
									<>
										<button type="button" className="btn btn-small core-chat-danger" onClick={() => deleteMessage(m)} data-testid="core-chat-delete-confirm">
											Confirmer la suppression
										</button>
										<button type="button" className="btn btn-ghost btn-small" onClick={() => setConfirmDeleteId(null)}>Annuler</button>
									</>
								) : (
									<button
										type="button" className="btn btn-ghost btn-small"
										onClick={() => setConfirmDeleteId(m.id)}
										aria-label={`Supprimer le message ${m.id}`}
										data-testid="core-chat-delete"
									>
										<Trash2 size={13} aria-hidden="true" /> Supprimer
									</button>
								)}
							</div>
						)}
					</div>
				))}
				{pending.map((p) => (
					<div key={p.id} className="msg msg-user core-chat-pending" data-testid="core-chat-pending" data-message-id={p.id}>
						<p className="msg-meta"><strong>Mathieux</strong> <span className="muted small">· shadow · {p.queued ? "en file (déconnecté)" : "envoi…"}</span></p>
						<p>{p.text}</p>
						<button type="button" className="btn btn-ghost btn-small" onClick={() => retryPending(p)} data-testid="core-chat-retry">
							Réessayer (même id)
						</button>
					</div>
				))}
				{eveTyping && <p className="muted small" role="status" data-testid="core-chat-typing">Eve écrit…</p>}
			</div>
			{attached.length > 0 && (
				<div className="core-chat-attached" aria-label="Pièces jointes à envoyer">
					{attached.map((a) => (
						<span key={a.file_id} className="core-chat-chip">
							{a.filename} ({fmtSize(a.size)})
							<button
								type="button" className="btn btn-ghost btn-small"
								aria-label={`Retirer ${a.filename}`}
								onClick={() => setAttached((list) => list.filter((x) => x.file_id !== a.file_id))}
							>
								<X size={13} aria-hidden="true" />
							</button>
						</span>
					))}
				</div>
			)}
			<form className="chat-form core-chat-form" onSubmit={(e) => { e.preventDefault(); send(); }}>
				<label className="sr-only" htmlFor="core-chat-input">Écrire un message à Eve</label>
				<textarea
					id="core-chat-input"
					value={draft}
					maxLength={8000}
					rows={2}
					onChange={(e) => onDraftChange(e.target.value)}
					onKeyDown={(e) => {
						if (e.key === "Enter" && !e.shiftKey) {
							e.preventDefault();
							send();
						}
					}}
					placeholder={iphone ? "Écrire à Eve…" : "Écrire à Eve (shadow)…"}
					autoComplete="off"
					enterKeyHint="send"
					data-testid="core-chat-input"
				/>
				{!iphone && (<>
				<input
					ref={fileRef}
					type="file"
					multiple
					hidden
					accept="image/png,image/jpeg,image/gif,image/webp,text/plain,application/pdf,audio/mpeg,audio/ogg,audio/wav"
					onChange={(e) => onFiles(e.target.files)}
					data-testid="core-chat-file"
				/>
				<button
					type="button" className="btn" disabled={uploading || attached.length >= 5}
					onClick={() => fileRef.current?.click()}
					aria-label="Joindre un fichier (5 Mio max, image, texte, PDF ou audio)"
					title="Joindre un fichier (5 Mio max)"
					data-testid="core-chat-attach"
				>
					<Paperclip size={16} aria-hidden="true" />
				</button>
				</>)}
				<button type="submit" className="btn btn-accent" disabled={uploading || (!draft.trim() && attached.length === 0)} aria-label="Envoyer le message" data-testid="core-chat-send">
					<Send size={16} aria-hidden="true" /> Envoyer
				</button>
			</form>
			<p className="muted small core-chat-foot">
				{iphone
					? "Chat iPhone : envoi, édition et suppression douce de tes messages. Autres sections en lecture seule ; Panneau, PTY et lancement Run jamais actionnables ici."
					: "Shadow uniquement : ce message ne part pas dans le chat v5 prod."} {draft.length}/8000
			</p>
		</div>
	);
}
