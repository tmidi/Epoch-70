//! What the system catalog says about the migrated schema: a table added later
//! without tenant isolation fails here. Needs `just up`.

mod support;

use support::{REFUSED, app, begin, create_tenant, owner, refusal, tenant_column, tenant_tables};

#[tokio::test]
async fn every_table_with_a_tenant_id_has_forced_rls_and_a_policy() {
    let mut owner = owner().await;
    for table in tenant_tables(&mut owner).await {
        let column = tenant_column(&table);
        let (enabled, forced, not_null): (bool, bool, bool) = sqlx::query_as(
            "SELECT c.relrowsecurity, c.relforcerowsecurity, a.attnotnull
             FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid
             WHERE c.oid = to_regclass('public.' || $1) AND a.attname = $2",
        )
        .bind(&table)
        .bind(column)
        .fetch_one(&mut owner)
        .await
        .unwrap();
        assert!(enabled, "{table}: row-level security is not enabled");
        assert!(forced, "{table}: row-level security is not forced");
        assert!(not_null, "{table}: {column} may be null");

        // Restrictive ones only take away: see
        // `the_restrictive_policies_are_exactly_these`.
        let permissive: Vec<(String, String, String, String, bool)> = sqlx::query_as(
            "SELECT coalesce(qual, ''), coalesce(with_check, ''), cmd, permissive,
                    roles = '{patchfleet_definer}'
             FROM pg_policies
             WHERE schemaname = 'public' AND tablename = $1 AND permissive <> 'RESTRICTIVE'",
        )
        .bind(&table)
        .fetch_all(&mut owner)
        .await
        .unwrap();
        let expected = format!(
            "({column} = (NULLIF(current_setting('app.tenant_id'::text, true), ''::text))::uuid)"
        );
        let (tenant, others): (Vec<_>, Vec<_>) =
            permissive.iter().partition(|(using, check, cmd, kind, _)| {
                *using == expected && *check == expected && cmd == "ALL" && kind == "PERMISSIVE"
            });
        assert_eq!(
            tenant.len(),
            1,
            "{table}: no tenant policy in {permissive:?}"
        );
        // Permissive policies add up: one for any other role would let the
        // services see more than their tenant.
        assert!(
            others.iter().all(|(.., definer_only)| *definer_only),
            "{table}: a further policy is not for patchfleet_definer alone: {others:?}"
        );
    }
}

/// What the services may not do within their tenant.
#[tokio::test]
async fn the_restrictive_policies_are_exactly_these() {
    let policies: Vec<String> = sqlx::query_scalar(
        "SELECT concat_ws(' | ', tablename, policyname, cmd, roles::text, qual, with_check)
         FROM pg_policies WHERE schemaname = 'public' AND permissive = 'RESTRICTIVE'
         ORDER BY tablename COLLATE \"C\", policyname COLLATE \"C\"",
    )
    .fetch_all(&mut owner().await)
    .await
    .unwrap();
    // The table, the name, the command, the roles, USING and WITH CHECK.
    assert_eq!(
        policies,
        [
            "agent_nonces | fresh_nonces_stay | DELETE | {patchfleet_app} \
             | (seen_at < (now() - '00:10:00'::interval))",
            "enrollment_tokens | revocation_is_final | UPDATE | {patchfleet_app} \
             | (revoked_at IS NULL) | true",
            "hosts | revocation_is_final | UPDATE | {patchfleet_app} \
             | (status = 'active'::text) | true",
        ]
    );
}

#[tokio::test]
async fn every_other_table_is_a_known_global_table() {
    let global: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c
         WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p')
           AND NOT EXISTS (
             SELECT FROM pg_attribute a
             WHERE a.attrelid = c.oid AND a.attname = 'tenant_id' AND NOT a.attisdropped)
         ORDER BY c.relname::text COLLATE \"C\"",
    )
    .fetch_all(&mut owner().await)
    .await
    .unwrap();
    assert_eq!(
        global,
        ["_sqlx_migrations", "login_throttle", "tenants", "users"]
    );
}

#[tokio::test]
async fn foreign_keys_between_tenant_tables_include_tenant_id() {
    let mut owner = owner().await;
    let tables = tenant_tables(&mut owner).await;
    // Each key with its pairs of columns, such as `tenant_id=tenant_id`.
    let keys: Vec<(String, String, String, Vec<String>)> = sqlx::query_as(
        "SELECT k.conname::text, t.relname::text, r.relname::text,
                array_agg(a.attname || '=' || b.attname)
         FROM pg_constraint k
         JOIN pg_class t ON t.oid = k.conrelid
         JOIN pg_class r ON r.oid = k.confrelid
         CROSS JOIN unnest(k.conkey, k.confkey) AS pair (own, referenced)
         JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = pair.own
         JOIN pg_attribute b ON b.attrelid = k.confrelid AND b.attnum = pair.referenced
         WHERE k.contype = 'f' AND k.connamespace = 'public'::regnamespace
         GROUP BY k.oid, k.conname, t.relname, r.relname",
    )
    .fetch_all(&mut owner)
    .await
    .unwrap();
    let mut checked = 0;
    for (key, table, referenced, pairs) in keys {
        if tables.contains(&table) && tables.contains(&referenced) {
            let wanted = format!("tenant_id={}", tenant_column(&referenced));
            assert!(pairs.contains(&wanted), "{key} pairs only {pairs:?}");
            checked += 1;
        }
    }
    assert!(checked > 0, "found no foreign key between tenant tables");
}

#[tokio::test]
async fn the_app_role_cannot_bypass_rls_and_owns_nothing() {
    let mut owner = owner().await;
    for role in ["patchfleet_app", "patchfleet_definer"] {
        let (powers, can_log_in, memberships): (Vec<bool>, bool, i64) = sqlx::query_as(
            "SELECT ARRAY[rolsuper, rolbypassrls, rolcreaterole, rolcreatedb], rolcanlogin,
                    (SELECT count(*) FROM pg_auth_members m WHERE m.member = r.oid)
             FROM pg_roles r WHERE rolname = $1",
        )
        .bind(role)
        .fetch_one(&mut owner)
        .await
        .unwrap();
        assert_eq!(
            powers, [false; 4],
            "{role}: super, bypassrls, createrole, createdb"
        );
        assert_eq!(memberships, 0, "{role} is a member of another role");
        if role == "patchfleet_definer" {
            assert!(!can_log_in, "{role} can log in");
        }
        let owned: Vec<String> = sqlx::query_scalar(
            "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' AND tableowner = $1",
        )
        .bind(role)
        .fetch_all(&mut owner)
        .await
        .unwrap();
        assert!(owned.is_empty(), "{role} owns {owned:?}");
    }
}

/// A grant that a later task needs is added here on purpose, never by accident.
#[tokio::test]
async fn the_app_role_has_exactly_these_table_grants() {
    // For a whole table, or `privilege(column)` for one column.
    let grants: Vec<String> = sqlx::query_scalar(
        "SELECT line COLLATE \"C\" FROM (
           SELECT c.relname || ' ' || g.privilege_type AS line
           FROM pg_class c, aclexplode(c.relacl) g
           WHERE c.relnamespace = 'public'::regnamespace
             AND g.grantee IN (0, 'patchfleet_app'::regrole)
           UNION ALL
           SELECT c.relname || ' ' || g.privilege_type || '(' || a.attname || ')'
           FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid, aclexplode(a.attacl) g
           WHERE c.relnamespace = 'public'::regnamespace
             AND g.grantee IN (0, 'patchfleet_app'::regrole)
         ) lines (line) ORDER BY 1",
    )
    .fetch_all(&mut owner().await)
    .await
    .unwrap();
    assert_eq!(
        grants,
        [
            "agent_nonces DELETE",
            "agent_nonces INSERT(host_id)",
            "agent_nonces INSERT(nonce)",
            "agent_nonces INSERT(tenant_id)",
            "agent_nonces SELECT",
            "audit_log INSERT(action)",
            "audit_log INSERT(actor_id)",
            "audit_log INSERT(actor_type)",
            "audit_log INSERT(details)",
            "audit_log INSERT(target_id)",
            "audit_log INSERT(target_type)",
            "audit_log INSERT(tenant_id)",
            "audit_log SELECT",
            "enrollment_tokens INSERT(created_by)",
            "enrollment_tokens INSERT(expires_at)",
            "enrollment_tokens INSERT(max_uses)",
            "enrollment_tokens INSERT(tenant_id)",
            "enrollment_tokens INSERT(token_hash)",
            "enrollment_tokens SELECT",
            "enrollment_tokens UPDATE(revoked_at)",
            "hosts SELECT",
            "hosts UPDATE(last_seen_at)",
            "hosts UPDATE(status)",
            "memberships SELECT",
            "sessions DELETE",
            "sessions INSERT(expires_at)",
            "sessions INSERT(tenant_id)",
            "sessions INSERT(token_hash)",
            "sessions INSERT(user_id)",
            "sessions SELECT",
            "tenant_signing_keys SELECT",
            "tenants SELECT",
        ]
    );
}

/// The migration gives patchfleet_definer CREATE for a moment.
#[tokio::test]
async fn neither_role_may_create_in_the_schema() {
    for role in ["patchfleet_app", "patchfleet_definer"] {
        let may_create: bool =
            sqlx::query_scalar("SELECT has_schema_privilege($1, 'public', 'CREATE')")
                .bind(role)
                .fetch_one(&mut owner().await)
                .await
                .unwrap();
        assert!(!may_create, "{role} may create objects in public");
    }
}

/// What the SECURITY DEFINER functions touch, and nothing else.
#[tokio::test]
async fn the_definer_role_has_exactly_these_grants() {
    // `table privilege`, with the columns when it is not for the whole table.
    let grants: Vec<String> = sqlx::query_scalar(
        "SELECT line COLLATE \"C\" FROM (
           SELECT c.relname || ' ' || g.privilege_type AS line
           FROM pg_class c, aclexplode(c.relacl) g
           WHERE c.relnamespace = 'public'::regnamespace
             AND g.grantee = 'patchfleet_definer'::regrole
           UNION ALL
           SELECT c.relname || ' ' || g.privilege_type || '('
                  || string_agg(a.attname::text, ',' ORDER BY a.attname::text COLLATE \"C\") || ')'
           FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid, aclexplode(a.attacl) g
           WHERE c.relnamespace = 'public'::regnamespace
             AND g.grantee = 'patchfleet_definer'::regrole
           GROUP BY c.relname, g.privilege_type
         ) lines (line) ORDER BY 1",
    )
    .fetch_all(&mut owner().await)
    .await
    .unwrap();
    assert_eq!(
        grants,
        [
            "audit_log INSERT(action,actor_id,actor_type,details,target_id,target_type,tenant_id)",
            "enrollment_tokens SELECT(expires_at,id,max_uses,revoked_at,tenant_id,token_hash,use_count)",
            "enrollment_tokens UPDATE(use_count)",
            "hosts INSERT(architecture,enrolled_with,hostname,os_id,os_version,public_key,tenant_id)",
            "hosts SELECT(id,public_key,status,tenant_id)",
            "login_throttle DELETE",
            "login_throttle INSERT",
            "login_throttle SELECT",
            "login_throttle UPDATE",
            "memberships SELECT(role,tenant_id,user_id)",
            "sessions SELECT(expires_at,id,tenant_id,token_hash,user_id)",
            "tenant_signing_keys SELECT(id,public_key,status,tenant_id)",
            "tenants SELECT(id,name,status)",
            "users SELECT(email,id,password_hash)",
        ]
    );
}

#[tokio::test]
async fn the_app_role_cannot_change_the_audit_log() {
    let tenant = create_tenant(&mut owner().await).await;
    let mut app = app().await;
    let mut tx = begin(&mut app, &tenant).await;
    sqlx::query(
        "INSERT INTO audit_log (tenant_id, actor_type, action, target_type)
         VALUES ($1::uuid, 'system', 'test.written', 'test')",
    )
    .bind(&tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    for statement in [
        "UPDATE audit_log SET action = 'test.changed'",
        "DELETE FROM audit_log",
        "TRUNCATE audit_log",
    ] {
        let mut tx = begin(&mut app, &tenant).await;
        let (code, message) = refusal(sqlx::query(statement).execute(&mut *tx).await, statement);
        assert_eq!(code, REFUSED, "{statement}: {message}");
    }

    let mut tx = begin(&mut app, &tenant).await;
    let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(actions, ["test.written"]);
}

#[tokio::test]
async fn ids_are_uuid_v7() {
    let mut owner = owner().await;
    let other_defaults: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.columns
         WHERE table_schema = 'public' AND column_name = 'id'
           AND column_default IS DISTINCT FROM 'uuidv7()'",
    )
    .fetch_all(&mut owner)
    .await
    .unwrap();
    assert!(other_defaults.is_empty(), "{other_defaults:?}");

    let tenant = create_tenant(&mut owner).await;
    let mut tx = begin(&mut owner, &tenant).await;
    let id: String = sqlx::query_scalar(
        "INSERT INTO audit_log (tenant_id, actor_type, action, target_type)
         VALUES ($1::uuid, 'system', 'test.written', 'test') RETURNING id::text",
    )
    .bind(&tenant)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    // xxxxxxxx-xxxx-Vxxx-…
    assert_eq!(id.as_bytes()[14], b'7', "{id}");
}
