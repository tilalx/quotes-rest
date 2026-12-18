FROM docker.io/library/maven:3.10.0-eclipse-temurin-27@sha256:a83dca2f65c72ace081f55a63231adbd6d88741caa4fdc68f7d5c9e450d1070c AS builder

WORKDIR /app

COPY pom.xml .
RUN mvn -B -q dependency:go-offline

COPY src ./src
RUN mvn -B package

FROM gcr.io/distroless/java25-debian13:nonroot@sha256:4618e7a1a1f5177222985347e1ffd503076f6be5837b89c8fd02800bd8551bde

# No shell in distroless: extra JVM flags go in JAVA_TOOL_OPTIONS, which the JVM reads itself.
ARG JAVA_OPTS=""
ENV JAVA_TOOL_OPTIONS=$JAVA_OPTS

WORKDIR /app
COPY --from=builder /app/target/*-jar-with-dependencies.jar /app/quotesrest.jar

EXPOSE 80

ENTRYPOINT ["java", "-jar", "/app/quotesrest.jar"]
