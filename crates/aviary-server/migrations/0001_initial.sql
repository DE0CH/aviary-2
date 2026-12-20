-- Aviary 2 Conversation Server canonical schema (PostgreSQL 17)

CREATE TABLE IF NOT EXISTS conversations (
    id UUID PRIMARY KEY,
    user_id TEXT NOT NULL,
    title TEXT NOT NULL,
    harness TEXT NOT NULL,
    model TEXT NOT NULL,
    sandbox_state TEXT NOT NULL DEFAULT 'absent',
    active_sandbox_id UUID,
    lease_epoch BIGINT NOT NULL DEFAULT 0,
    forked_from_conversation_id UUID REFERENCES conversations(id) ON DELETE SET NULL,
    fork_summary TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    search_vector tsvector GENERATED ALWAYS AS (
        to_tsvector('english', coalesce(title, '') || ' ' || coalesce(fork_summary, ''))
    ) STORED
);

CREATE INDEX IF NOT EXISTS idx_conversations_user_updated
    ON conversations (user_id, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_conversations_search
    ON conversations USING GIN (search_vector);

CREATE TABLE IF NOT EXISTS events (
    seq BIGSERIAL PRIMARY KEY,
    id UUID NOT NULL UNIQUE,
    conversation_id UUID NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    sandbox_id UUID,
    lease_epoch BIGINT NOT NULL DEFAULT 0,
    correlation_id TEXT NOT NULL,
    event_type TEXT NOT NULL,
    payload JSONB NOT NULL,
    search_text TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    search_vector tsvector GENERATED ALWAYS AS (
        to_tsvector('english', coalesce(search_text, ''))
    ) STORED
);

CREATE INDEX IF NOT EXISTS idx_events_conv_seq
    ON events (conversation_id, seq ASC);
CREATE INDEX IF NOT EXISTS idx_events_search
    ON events USING GIN (search_vector);

CREATE TABLE IF NOT EXISTS pending_prompts (
    id UUID PRIMARY KEY,
    conversation_id UUID NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    sandbox_id UUID,
    lease_epoch BIGINT NOT NULL DEFAULT 0,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    kind JSONB NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    answer JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    resolved_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_pending_prompts_conv
    ON pending_prompts (conversation_id, created_at ASC);

CREATE TABLE IF NOT EXISTS files (
    id UUID PRIMARY KEY,
    conversation_id UUID NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    content_type TEXT NOT NULL,
    size_bytes BIGINT NOT NULL,
    sha256 TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_files_conv
    ON files (conversation_id, created_at ASC);
