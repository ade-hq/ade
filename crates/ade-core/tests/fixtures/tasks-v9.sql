INSERT INTO projects (
  id, key, name, path, canonical_path, file_id, common_dir, common_dir_file_id, default_branch,
  state, added_at, updated_at, agent_mode
) VALUES ('p', 'shop', 'Shop', '/shop', '/shop', '1:1', '/shop/.git', '1:2', 'main', 'ok', 1, 2, 'team');
INSERT INTO worktrees (id, project_id, path, canonical_path, location, origin, state, created_at, updated_at)
  VALUES ('w', 'p', '/shop', '/shop', 'main', 'discovered', 'ready', 1, 2);
INSERT INTO roles (id, project_id, key, title, client, worktree_id, state, created_at, updated_at, first_prompt)
  VALUES ('lead', 'p', 'lead', 'Lead', 'codex', 'w', 'never_started', 1, 2, 'Keep this brief'),
         ('worker', 'p', 'worker', 'Worker', 'claude_code', NULL, 'never_started', 1, 2, NULL);
INSERT INTO accounts (
  id, client, label, kind, home_path, home_canonical, home_file_id, home_location, home_origin,
  projection, sign_in, created_at, updated_at
) VALUES ('a', 'codex', 'Test account', 'subscription', '/account', '/account', '1:3', 'ade',
          'created', 'ade', '{}', 1, 2);
INSERT INTO role_accounts VALUES ('lead', 'codex', 'a');
INSERT INTO project_account_settings (project_id, auto_move) VALUES ('p', 0);
INSERT INTO project_accounts (project_id, account_id, position) VALUES ('p', 'a', 0);
INSERT INTO operations (op_id, op, args_hash, scope, principal, state, core_instance, created_at, updated_at)
  VALUES ('01a254bc-f780-7100-8100-5eed00000100', 'agent.start', '00', '{}', '{}', 'running', 'core', 1, 2);
INSERT INTO terminals (
 id, project_id, worktree_id, cwd, cwd_canonical, shell_program, shell_args, env_names, cols, rows,
 state, generation, position, created_at, updated_at, role_id
) VALUES ('t', 'p', 'w', '/shop', '/shop', '/bin/sh', '[]', '[]', 80, 24, 'running', 1, 0, 1, 2, 'lead');
INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical, core_instance, started_at)
  VALUES ('t', 1, 'running', 'boot', 'unknown', '/shop', 'core', 1);
INSERT INTO adapter_cursors VALUES ('t', 1, '/transcript', 0, 15);
INSERT INTO usage_records VALUES ('codex', 'session', 'event', 2);
INSERT INTO usage_buckets (
 terminal_id, generation, session_id, model, hour, project_id, role_id, client, account_id,
 input_tokens, cache_read_tokens, cache_write_tokens, output_tokens, source
) VALUES ('t', 1, 'session', 'model', 0, 'p', 'lead', 'codex', 'a', 1, 2, 3, 4, 'hook');
INSERT INTO project_creations (
  id, op_id, key, name, kind, path, canonical_path, agent_mode, plan, plan_hash, steps, project_id,
  state, created_at, updated_at
) VALUES ('creation', 'operation', 'shop', 'Shop', 'new', '/shop', '/shop', 'team', '{}', 'hash',
          '{}', 'p', 'done', 1, 2);
INSERT INTO role_handovers (
  id, role_id, terminal_id, op_id, kind, from_generation, phase, phase_started_at, request, note,
  pack_dir, created_at
) VALUES ('h', 'lead', 't', 'operation', 'fresh_session', 1, 'done', 2, '{}', '{}', '/pack', 1);
UPDATE roles
  SET seat = 'pm', started_by = '{"kind":"cli","session":"planning"}', keep = '{"until":null}'
  WHERE id = 'lead';
INSERT INTO control_sessions (name, project_id, seat, proof_sha256, created_at, expires_at)
  VALUES ('planning', 'p', 'pm', zeroblob(32), 1, 9000000000000);
INSERT INTO control_overage (project_id, account_id, overage, consented_at)
  VALUES ('p', 'a', 'possible', 2);
