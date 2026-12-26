use super::*;

pub(super) fn trace_provider(
    resource: &Resource,
    exporter: Option<SpanExporter>,
) -> SdkTracerProvider {
    let builder = SdkTracerProvider::builder().with_resource(resource.clone());
    let Some(exporter) = exporter else {
        return builder.with_sampler(Sampler::AlwaysOff).build();
    };
    let batch = SpanBatchConfig::default()
        .with_max_queue_size(MAX_QUEUE)
        .with_max_export_batch_size(MAX_BATCH)
        .with_scheduled_delay(BATCH_DELAY)
        .build();
    builder
        .with_sampler(Sampler::AlwaysOn)
        .with_span_processor(
            BatchSpanProcessor::builder(exporter)
                .with_batch_config(batch)
                .build(),
        )
        .build()
}

pub(super) fn meter_provider(
    resource: &Resource,
    exporter: Option<MetricExporter>,
) -> SdkMeterProvider {
    let builder = SdkMeterProvider::builder().with_resource(resource.clone());
    match exporter {
        Some(exporter) => builder.with_reader(
            PeriodicReader::builder(exporter)
                .with_interval(METRIC_INTERVAL)
                .build(),
        ),
        None => builder,
    }
    .build()
}

pub(super) fn logger_provider(
    resource: &Resource,
    exporter: Option<LogExporter>,
) -> SdkLoggerProvider {
    let builder = SdkLoggerProvider::builder().with_resource(resource.clone());
    let Some(exporter) = exporter else {
        return builder.build();
    };
    let batch = LogBatchConfig::default()
        .with_max_queue_size(MAX_QUEUE)
        .with_max_export_batch_size(MAX_BATCH)
        .with_scheduled_delay(BATCH_DELAY)
        .build();
    builder
        .with_log_processor(
            BatchLogProcessor::builder(exporter)
                .with_batch_config(batch)
                .build(),
        )
        .build()
}
