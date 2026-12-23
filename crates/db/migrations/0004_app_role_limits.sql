-- What patchfleet_app may not do even within the tenant that is set. The role
-- needs none of it, and code that got hold of its connection would.

-- Revocation is final. These policies are restrictive: a row must pass them and
-- the tenant's policy. USING looks at the row as it is, so one that is revoked is
-- not there for an UPDATE. WITH CHECK looks at the row as it becomes. Without it,
-- USING would apply there too and refuse the revocation itself; the tenant's
-- policy still checks the new row.

CREATE POLICY revocation_is_final ON hosts
  AS RESTRICTIVE FOR UPDATE TO patchfleet_app
  USING (status = 'active') WITH CHECK (true);

CREATE POLICY revocation_is_final ON enrollment_tokens
  AS RESTRICTIVE FOR UPDATE TO patchfleet_app
  USING (revoked_at IS NULL) WITH CHECK (true);

-- A signed request passes for 10 minutes: from 5 before its timestamp to 5 after.
-- Until then its nonce stays.
CREATE POLICY fresh_nonces_stay ON agent_nonces
  AS RESTRICTIVE FOR DELETE TO patchfleet_app
  USING (seen_at < now() - interval '10 minutes');

-- The database sets IDs, times and counters: the role may write the other columns
-- only. A right on a whole table would include them all, so it goes first.

REVOKE INSERT ON sessions, enrollment_tokens, agent_nonces, audit_log FROM patchfleet_app;
GRANT INSERT (tenant_id, user_id, token_hash, expires_at) ON sessions TO patchfleet_app;
GRANT INSERT (tenant_id, token_hash, max_uses, expires_at, created_by)
  ON enrollment_tokens TO patchfleet_app;
GRANT INSERT (tenant_id, host_id, nonce) ON agent_nonces TO patchfleet_app;
GRANT INSERT (tenant_id, actor_type, actor_id, action, target_type, target_id, details)
  ON audit_log TO patchfleet_app;

-- Bounds, for every role. The API's own are 7 days and 12 hours: the rest is for a
-- difference between its clock and the database's. The API has always kept to them,
-- so the rows it wrote pass. If a row does not, this migration fails and changes
-- nothing: somebody else wrote that row and should look at it.
--
-- The difference of two times, not `created_at + interval`: that sum depends on
-- the session's time zone, and the condition of a CHECK must not change.

ALTER TABLE enrollment_tokens
  ADD CONSTRAINT enrollment_tokens_max_uses_bound CHECK (max_uses <= 10000),
  ADD CONSTRAINT enrollment_tokens_lifetime_bound
    CHECK (expires_at - created_at <= interval '8 days');

ALTER TABLE sessions
  ADD CONSTRAINT sessions_lifetime_bound
    CHECK (expires_at - created_at <= interval '13 hours');

-- The system has no ID and every other actor has one. An entry of a user without
-- an ID could not be read, nor could the page of the audit log that it is on.
ALTER TABLE audit_log
  ADD CONSTRAINT audit_log_actor_id_matches_type
    CHECK ((actor_type = 'system') = (actor_id IS NULL));
