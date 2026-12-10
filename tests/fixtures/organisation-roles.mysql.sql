-- laravel-rust-pbac v0.1.0, with organisations enabled and the default time_precision (6).

CREATE TABLE `migrations` (
  `id` int unsigned NOT NULL AUTO_INCREMENT,
  `migration` varchar(255) NOT NULL,
  `batch` int NOT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB;

CREATE TABLE `roles` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `organisation_id` bigint unsigned DEFAULT NULL,
  `name` varchar(255) NOT NULL,
  `created_at` datetime(6) DEFAULT NULL,
  `updated_at` datetime(6) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `roles_name_unique` (`organisation_id`,`name`),
  KEY `roles_organisation_foreign_key_index` (`organisation_id`)
) ENGINE=InnoDB;

CREATE TABLE `permissions` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `name` varchar(255) NOT NULL,
  `created_at` datetime(6) DEFAULT NULL,
  `updated_at` datetime(6) DEFAULT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `permissions_name_unique` (`name`)
) ENGINE=InnoDB;

CREATE TABLE `role_has_permissions` (
  `permission_id` bigint unsigned NOT NULL,
  `role_id` bigint unsigned NOT NULL,
  `target_type` varchar(255) DEFAULT NULL,
  `target_id` bigint unsigned DEFAULT NULL,
  UNIQUE KEY `role_has_permissions_role_permission_target_unique` (`role_id`,`permission_id`,`target_type`,`target_id`),
  KEY `role_has_permissions_permission_id_foreign` (`permission_id`),
  KEY `role_has_permissions_role_permission_index` (`role_id`,`permission_id`),
  KEY `role_has_permissions_target_index` (`target_type`,`target_id`),
  CONSTRAINT `role_has_permissions_permission_id_foreign` FOREIGN KEY (`permission_id`) REFERENCES `permissions` (`id`) ON DELETE CASCADE,
  CONSTRAINT `role_has_permissions_role_id_foreign` FOREIGN KEY (`role_id`) REFERENCES `roles` (`id`) ON DELETE CASCADE,
  CONSTRAINT `role_has_permissions_target_pair_check` CHECK ((((`target_type` is null) and (`target_id` is null)) or ((`target_type` is not null) and (`target_id` is not null))))
) ENGINE=InnoDB;

CREATE TABLE `model_has_roles` (
  `role_id` bigint unsigned NOT NULL,
  `model_type` varchar(255) NOT NULL,
  `model_id` bigint unsigned NOT NULL,
  UNIQUE KEY `model_has_roles_role_model_unique` (`role_id`,`model_type`,`model_id`),
  KEY `model_has_roles_model_index` (`model_type`,`model_id`),
  CONSTRAINT `model_has_roles_role_id_foreign` FOREIGN KEY (`role_id`) REFERENCES `roles` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB;

INSERT INTO migrations (migration, batch) VALUES ('0001_01_01_000001_create_roles_table', 1), ('0001_01_01_000002_create_permissions_table', 1), ('0001_01_01_000003_create_role_has_permissions_table', 1), ('0001_01_01_000004_create_model_has_roles_table', 1);
INSERT INTO roles (id, organisation_id, name) VALUES (1, NULL, 'support'), (2, 7, 'admin'), (3, 8, 'admin'), (5, 7, 'editor');
INSERT INTO permissions (id, name) VALUES (1, 'tickets.view'), (2, 'members.invite');
UPDATE roles SET created_at = '2024-01-02 03:04:05.123456', updated_at = '2024-02-03 04:05:06.123456' WHERE id = 1;
UPDATE permissions SET created_at = '2024-01-02 03:04:05.123456', updated_at = '2024-02-03 04:05:06.123456' WHERE id = 1;
INSERT INTO role_has_permissions (permission_id, role_id, target_type, target_id) VALUES (1, 1, NULL, NULL), (2, 2, NULL, NULL), (2, 3, 'post', 4);
INSERT INTO model_has_roles (role_id, model_type, model_id) VALUES (1, 'user', 1), (2, 'user', 1), (3, 'user', 2);
