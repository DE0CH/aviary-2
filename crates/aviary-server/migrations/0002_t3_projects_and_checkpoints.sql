-- Aviary 2 T3-inspired contracts: Projects, ModelSelection effort/mode, numbered Turns, and per-turn Git CheckpointDiffs.

CREATE TABLE IF NOT EXISTS projects (
    id UUID PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    repo_url TEXT,
    default_branch TEXT NOT NULL DEFAULT 'main',
    scripts JSONB NOT NULL DEFAULT '[]'::jsonb,
    default_model_selection JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_projects_user_updated
    ON projects (user_id, updated_at DESC);

ALTER TABLE conversations
    ADD COLUMN IF NOT EXISTS project_id UUID REFERENCES projects(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS effort TEXT,
    ADD COLUMN IF NOT EXISTS interaction_mode TEXT,
    ADD COLUMN IF NOT EXISTS turn_count INTEGER NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS idx_conversations_project
    ON conversations (project_id);

ALTER TABLE events
    ADD COLUMN IF NOT EXISTS turn_index INTEGER NOT NULL DEFAULT 0;

CREATE TABLE IF NOT EXISTS checkpoints (
    id UUID PRIMARY KEY,
    conversation_id UUID NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    turn_index INTEGER NOT NULL,
    git_ref TEXT NOT NULL,
    files_changed INTEGER NOT NULL DEFAULT 0,
    insertions INTEGER NOT NULL DEFAULT 0,
    deletions INTEGER NOT NULL DEFAULT 0,
    diff TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_checkpoints_conv_turn
    ON checkpoints (conversation_id, turn_index ASC);

CREATE TABLE IF NOT EXISTS queued_controls (
    id BIGSERIAL PRIMARY KEY,
    conversation_id UUID NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    payload JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_queued_controls_conv
    ON queued_controls (conversation_id, id ASC);
