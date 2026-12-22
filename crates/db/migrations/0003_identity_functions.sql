-- What the API must do before it knows the tenant: narrow SECURITY DEFINER
-- functions, owned by patchfleet_definer, which has a policy and a grant for
-- exactly what they touch.
--
-- An owner of the database that is not a superuser must be a member of
-- patchfleet_definer (WITH SET TRUE) to give it the functions.

GRANT USAGE ON SCHEMA public TO patchfleet_definer;

GRANT SELECT (id, email, password_hash) ON users TO patchfleet_definer;
GRANT SELECT, INSERT, UPDATE, DELETE ON login_throttle TO patchfleet_definer;

GRANT SELECT (id, name, status) ON tenants TO patchfleet_definer;
CREATE POLICY definer_select ON tenants
  FOR SELECT TO patchfleet_definer USING (true);

GRANT SELECT (tenant_id, user_id, role) ON memberships TO patchfleet_definer;
CREATE POLICY definer_select ON memberships
  FOR SELECT TO patchfleet_definer USING (true);

GRANT SELECT (id, tenant_id, user_id, token_hash, expires_at) ON sessions TO patchfleet_definer;
CREATE POLICY definer_select ON sessions
  FOR SELECT TO patchfleet_definer USING (true);

GRANT SELECT (id, tenant_id, token_hash, max_uses, use_count, expires_at, revoked_at),
      UPDATE (use_count)
  ON enrollment_tokens TO patchfleet_definer;
CREATE POLICY definer_select ON enrollment_tokens
  FOR SELECT TO patchfleet_definer USING (true);
CREATE POLICY definer_update ON enrollment_tokens
  FOR UPDATE TO patchfleet_definer USING (true) WITH CHECK (true);

GRANT SELECT (id, tenant_id, public_key, status) ON tenant_signing_keys TO patchfleet_definer;
CREATE POLICY definer_select ON tenant_signing_keys
  FOR SELECT TO patchfleet_definer USING (true);

GRANT SELECT (id, tenant_id, public_key, status),
      INSERT (tenant_id, hostname, os_id, os_version, architecture, public_key, enrolled_with)
  ON hosts TO patchfleet_definer;
CREATE POLICY definer_select ON hosts
  FOR SELECT TO patchfleet_definer USING (true);
CREATE POLICY definer_insert ON hosts
  FOR INSERT TO patchfleet_definer WITH CHECK (true);

GRANT INSERT (tenant_id, actor_type, actor_id, action, target_type, target_id, details)
  ON audit_log TO patchfleet_definer;
CREATE POLICY definer_insert ON audit_log
  FOR INSERT TO patchfleet_definer WITH CHECK (true);

-- The functions name every table with its schema: PostgreSQL looks for a table in
-- the caller's temporary schema first when the search_path does not mention it.

-- One row per membership in an active tenant; one with nulls for a user without
-- any; none for an unknown address.
CREATE FUNCTION login_lookup(p_email text)
RETURNS TABLE (user_id uuid, password_hash text, tenant_id uuid, tenant_name text, role text)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
  SELECT u.id, u.password_hash, m.tenant_id, m.name, m.role
  FROM public.users u
  LEFT JOIN (
    SELECT ms.user_id, ms.tenant_id, t.name, ms.role
    FROM public.memberships ms
    JOIN public.tenants t ON t.id = ms.tenant_id AND t.status = 'active'
  ) m ON m.user_id = u.id
  WHERE u.email = lower(p_email)
  ORDER BY m.name, m.tenant_id
$$;

-- Counts an attempt under every key and returns null; or, when a key is at its
-- limit, counts nothing and returns the seconds until the last such key is free.
CREATE FUNCTION throttle_attempt(p_keys text[], p_limits bigint[], p_window_seconds double precision)
RETURNS double precision
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
DECLARE
  v_window  interval := make_interval(secs => p_window_seconds);
  v_key     text;
  v_limit   bigint;
  v_left    interval;
  v_longest interval;
BEGIN
  -- Always in the same order, so that two attempts cannot wait for each other.
  FOR v_key, v_limit IN
    SELECT k.key, min(k.max) FROM unnest(p_keys, p_limits) AS k (key, max)
    GROUP BY k.key ORDER BY k.key
  LOOP
    -- One statement tests and counts. It locks the row even when it changes
    -- nothing, so the count cannot move before the SELECT below.
    INSERT INTO public.login_throttle AS t (key, window_start, failures)
    VALUES (v_key, now(), 1)
    ON CONFLICT (key) DO UPDATE SET
      window_start = CASE WHEN t.window_start <= now() - v_window
                          THEN now() ELSE t.window_start END,
      failures     = CASE WHEN t.window_start <= now() - v_window
                          THEN 1 ELSE t.failures + 1 END
    WHERE t.window_start <= now() - v_window OR t.failures < v_limit;
    IF NOT FOUND THEN
      SELECT t.window_start + v_window - now() INTO v_left
      FROM public.login_throttle t WHERE t.key = v_key;
      v_longest := greatest(v_longest, v_left);
    END IF;
  END LOOP;
  IF v_longest IS NOT NULL THEN
    -- Takes back what the loop counted under the other keys.
    RAISE EXCEPTION 'blocked' USING ERRCODE = 'PF002';
  END IF;
  RETURN NULL;
EXCEPTION WHEN SQLSTATE 'PF002' THEN
  -- An attempt that waited for a newer window sees its start in the future.
  RETURN extract(epoch FROM least(v_longest, v_window));
END
$$;

CREATE FUNCTION throttle_forgive(p_clear text[], p_uncount text[])
RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
BEGIN
  -- In the order of throttle_attempt.
  PERFORM FROM public.login_throttle t
  WHERE t.key = ANY (p_clear || p_uncount) ORDER BY t.key FOR UPDATE;
  DELETE FROM public.login_throttle t WHERE t.key = ANY (p_clear);
  UPDATE public.login_throttle t SET failures = t.failures - 1
  WHERE t.key = ANY (p_uncount) AND t.failures > 0;
END
$$;

-- The role comes from the membership as it is now.
CREATE FUNCTION session_lookup(p_token_hash bytea)
RETURNS TABLE (session_id uuid, tenant_id uuid, user_id uuid, role text, expires_at timestamptz)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
  SELECT s.id, s.tenant_id, s.user_id, m.role, s.expires_at
  FROM public.sessions s
  JOIN public.memberships m ON m.tenant_id = s.tenant_id AND m.user_id = s.user_id
  JOIN public.tenants t ON t.id = s.tenant_id AND t.status = 'active'
  WHERE s.token_hash = p_token_hash AND s.expires_at > now()
$$;

-- No row when the token is not valid. An error undoes the use of the token.
CREATE FUNCTION enroll_host(
  p_token_hash bytea, p_public_key bytea, p_hostname text, p_os_id text, p_os_version text,
  p_architecture text)
RETURNS TABLE (host_id uuid, tenant_id uuid, signing_key_id uuid, signing_public_key bytea)
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
DECLARE
  v_token      uuid;
  v_tenant     uuid;
  v_host       uuid;
  v_key        uuid;
  v_public_key bytea;
BEGIN
  -- One statement tests and counts: a second use waits for the first and then
  -- tests the new count.
  UPDATE public.enrollment_tokens t SET use_count = t.use_count + 1
  WHERE t.token_hash = p_token_hash AND t.revoked_at IS NULL AND t.expires_at > now()
    AND t.use_count < t.max_uses
    AND EXISTS (SELECT FROM public.tenants n WHERE n.id = t.tenant_id AND n.status = 'active')
  RETURNING t.id, t.tenant_id INTO v_token, v_tenant;
  IF NOT FOUND THEN
    RETURN;
  END IF;

  SELECT k.id, k.public_key INTO v_key, v_public_key
  FROM public.tenant_signing_keys k WHERE k.tenant_id = v_tenant AND k.status = 'active';
  IF NOT FOUND THEN
    RAISE EXCEPTION 'the tenant has no active signing key' USING ERRCODE = 'PF001';
  END IF;

  INSERT INTO public.hosts AS h
    (tenant_id, hostname, os_id, os_version, architecture, public_key, enrolled_with)
  VALUES (v_tenant, p_hostname, p_os_id, p_os_version, p_architecture, p_public_key, v_token)
  RETURNING h.id INTO v_host;

  INSERT INTO public.audit_log
    (tenant_id, actor_type, actor_id, action, target_type, target_id, details)
  VALUES (v_tenant, 'enrollment_token', v_token, 'host.enrolled', 'host', v_host,
          jsonb_build_object('hostname', p_hostname));

  RETURN QUERY SELECT v_host, v_tenant, v_key, v_public_key;
END
$$;

CREATE FUNCTION host_lookup(p_host_id uuid)
RETURNS TABLE (tenant_id uuid, public_key bytea, status text)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog, public
AS $$
  SELECT h.tenant_id, h.public_key, h.status
  FROM public.hosts h
  JOIN public.tenants t ON t.id = h.tenant_id AND t.status = 'active'
  WHERE h.id = p_host_id
$$;

-- Rights first: after the change of owner, one that is not a superuser may no
-- longer be able to set them. A new owner needs CREATE on the schema, only for
-- the moment of the change.
GRANT CREATE ON SCHEMA public TO patchfleet_definer;
DO $$
DECLARE
  v_function regprocedure;
BEGIN
  FOREACH v_function IN ARRAY ARRAY[
    'login_lookup(text)',
    'throttle_attempt(text[], bigint[], double precision)',
    'throttle_forgive(text[], text[])',
    'session_lookup(bytea)',
    'enroll_host(bytea, bytea, text, text, text, text)',
    'host_lookup(uuid)'
  ]::regprocedure[]
  LOOP
    EXECUTE format('REVOKE ALL ON FUNCTION %s FROM PUBLIC', v_function);
    EXECUTE format('GRANT EXECUTE ON FUNCTION %s TO patchfleet_app', v_function);
    EXECUTE format('ALTER FUNCTION %s OWNER TO patchfleet_definer', v_function);
  END LOOP;
END
$$;
REVOKE CREATE ON SCHEMA public FROM patchfleet_definer;
