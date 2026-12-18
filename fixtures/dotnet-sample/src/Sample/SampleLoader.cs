namespace Sample;

/// <summary>Loads lab samples from a source. Fixture for ChimpIDE quickstart V1.</summary>
public sealed class SampleLoader(ISampleSource source)
{
    public async Task<SampleRecord> LoadAsync(string id, CancellationToken ct = default)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(id);
        return await source.FetchAsync(id, ct).ConfigureAwait(false);
    }
}

public interface ISampleSource
{
    Task<SampleRecord> FetchAsync(string id, CancellationToken ct);
}

public sealed record SampleRecord(string Id, string Lot, decimal Value);
