FROM docker.io/library/maven:3.10.2-eclipse-temurin-27@sha256:f290c21ed5f807f94c4d9cb4bfd7d73fa2be3b3905ee508130352935eea0e23f AS builder

WORKDIR /app

COPY pom.xml .
RUN mvn -B -q dependency:go-offline

COPY src ./src
RUN mvn -B package

FROM gcr.io/distroless/java25-debian13:nonroot@sha256:1824306a43ade0e23658a606e8b6bd4422778a5e5d437cfc7c4035dce32396ca

# No shell in distroless: extra JVM flags go in JAVA_TOOL_OPTIONS, which the JVM reads itself.
ARG JAVA_OPTS=""
ENV JAVA_TOOL_OPTIONS=$JAVA_OPTS

WORKDIR /app
COPY --from=builder /app/target/*-jar-with-dependencies.jar /app/quotesrest.jar

EXPOSE 80

ENTRYPOINT ["java", "-jar", "/app/quotesrest.jar"]
