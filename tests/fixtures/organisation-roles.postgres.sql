-- laravel-rust-pbac v0.1.0, with organisations enabled and the default time_precision (6).

CREATE TABLE migrations (
    id serial PRIMARY KEY,
    migration varchar(255) NOT NULL,
    batch integer NOT NULL
);

CREATE TABLE roles (
    id bigserial PRIMARY KEY,
    organisation_id bigint,
    name varchar(255) NOT NULL,
    created_at timestamp(6) without time zone,
    updated_at timestamp(6) without time zone
);
CREATE INDEX roles_organisation_foreign_key_index ON roles (organisation_id);
CREATE UNIQUE INDEX roles_global_name_unique ON roles (name) WHERE organisation_id IS NULL;
CREATE UNIQUE INDEX roles_organisation_name_unique ON roles (organisation_id, name) WHERE organisation_id IS NOT NULL;

CREATE TABLE permissions (
    id bigserial PRIMARY KEY,
    name varchar(255) NOT NULL,
    created_at timestamp(6) without time zone,
    updated_at timestamp(6) without time zone,
    CONSTRAINT permissions_name_unique UNIQUE (name)
);

CREATE TABLE role_has_permissions (
    permission_id bigint NOT NULL,
    role_id bigint NOT NULL,
    target_type varchar(255),
    target_id bigint,
    CONSTRAINT role_has_permissions_permission_id_foreign FOREIGN KEY (permission_id) REFERENCES permissions (id) ON DELETE CASCADE,
    CONSTRAINT role_has_permissions_role_id_foreign FOREIGN KEY (role_id) REFERENCES roles (id) ON DELETE CASCADE,
    CONSTRAINT role_has_permissions_target_pair_check CHECK (
        (target_type IS NULL AND target_id IS NULL) OR (target_type IS NOT NULL AND target_id IS NOT NULL)
    )
);
CREATE INDEX role_has_permissions_role_permission_index ON role_has_permissions (role_id, permission_id);
CREATE INDEX role_has_permissions_target_index ON role_has_permissions (target_type, target_id);
CREATE UNIQUE INDEX role_has_permissions_broad_unique ON role_has_permissions (role_id, permission_id)
    WHERE target_type IS NULL AND target_id IS NULL;
CREATE UNIQUE INDEX role_has_permissions_target_unique ON role_has_permissions (role_id, permission_id, target_type, target_id)
    WHERE target_type IS NOT NULL AND target_id IS NOT NULL;

CREATE TABLE model_has_roles (
    role_id bigint NOT NULL,
    model_type varchar(255) NOT NULL,
    model_id bigint NOT NULL,
    CONSTRAINT model_has_roles_role_id_foreign FOREIGN KEY (role_id) REFERENCES roles (id) ON DELETE CASCADE,
    CONSTRAINT model_has_roles_role_model_unique UNIQUE (role_id, model_type, model_id)
);
CREATE INDEX model_has_roles_model_index ON model_has_roles (model_type, model_id);

INSERT INTO migrations (migration, batch) VALUES ('0001_01_01_000001_create_roles_table', 1), ('0001_01_01_000002_create_permissions_table', 1), ('0001_01_01_000003_create_role_has_permissions_table', 1), ('0001_01_01_000004_create_model_has_roles_table', 1);
INSERT INTO roles (id, organisation_id, name) VALUES (1, NULL, 'support'), (2, 7, 'admin'), (3, 8, 'admin'), (5, 7, 'editor');
INSERT INTO permissions (id, name) VALUES (1, 'tickets.view'), (2, 'members.invite');
UPDATE roles SET created_at = '2024-01-02 03:04:05.123456', updated_at = '2024-02-03 04:05:06.123456' WHERE id = 1;
UPDATE permissions SET created_at = '2024-01-02 03:04:05.123456', updated_at = '2024-02-03 04:05:06.123456' WHERE id = 1;
INSERT INTO role_has_permissions (permission_id, role_id, target_type, target_id) VALUES (1, 1, NULL, NULL), (2, 2, NULL, NULL), (2, 3, 'post', 4);
INSERT INTO model_has_roles (role_id, model_type, model_id) VALUES (1, 'user', 1), (2, 'user', 1), (3, 'user', 2);
