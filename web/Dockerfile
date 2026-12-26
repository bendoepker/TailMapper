# Stage 1: Grab Java 17 from JRE base image
FROM eclipse-temurin:17-jre-jammy AS jre

# Stage 2: Grab liquibase 5.0.4 & PostgreSQL driver from Liquibase base image
FROM liquibase/liquibase:5.0.4 AS liquibase
RUN lpm add postgresql --global

# Stage 3: Set up the python base image (the actual base image)
FROM python:3.14-slim

ENV JAVA_HOME=/opt/java/openjdk
ENV LIQUIBASE_HOME=/opt/liquibase
ENV PATH="${JAVA_HOME}/bin:${LIQUIBASE_HOME}:${PATH}"
ENV APP_CONFIG=/config.json

WORKDIR /app

COPY --from=jre $JAVA_HOME $JAVA_HOME
COPY --from=liquibase /liquibase $LIQUIBASE_HOME

COPY pyproject.toml .

RUN pip install --no-cache-dir .

COPY entrypoint.sh .
COPY default.config.json .
COPY migrations/ ./migrations/
COPY src/ ./src/

EXPOSE 8000

CMD ["bash", "./entrypoint.sh"]
