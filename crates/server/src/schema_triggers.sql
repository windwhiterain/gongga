
CREATE TRIGGER IF NOT EXISTS session_context_reset
AFTER UPDATE OF context_tokens ON sessions
WHEN NEW.context_tokens = 0 AND OLD.context_tokens <> 0
BEGIN
    UPDATE sessions
       SET context_generation = context_generation + 1
     WHERE id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS context_no_update
BEFORE UPDATE ON messages
BEGIN
    SELECT RAISE(ABORT, 'context is append only: no API may change a written row');
END;

CREATE TRIGGER IF NOT EXISTS context_cut_tail_only
BEFORE DELETE ON messages
WHEN OLD.[index] < (SELECT MAX([index]) FROM messages WHERE session_id = OLD.session_id)
     AND EXISTS(SELECT 1 FROM sessions WHERE id = OLD.session_id)
BEGIN
    SELECT RAISE(ABORT, 'context may only be cut at its tail');
END;
