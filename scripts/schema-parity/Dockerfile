# PHP with the three database drivers, for laravel-pbac's migrations and the schema dump.
FROM php:8.4-cli

RUN apt-get update \
  && apt-get install -y --no-install-recommends git unzip libpq-dev \
  && docker-php-ext-install pdo_pgsql pdo_mysql \
  && rm -rf /var/lib/apt/lists/*

COPY --from=composer:2 /usr/bin/composer /usr/local/bin/composer
