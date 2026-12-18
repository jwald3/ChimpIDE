using Sample;
using Xunit;

public class SampleLoaderTests
{
    private sealed class FakeSource : ISampleSource
    {
        public Task<SampleRecord> FetchAsync(string id, CancellationToken ct) =>
            Task.FromResult(new SampleRecord(id, "LOT-1", 1.5m));
    }

    [Fact]
    public async Task LoadAsync_ReturnsRecordFromSource()
    {
        var loader = new SampleLoader(new FakeSource());
        var record = await loader.LoadAsync("S-100");
        Assert.Equal("S-100", record.Id);
    }

    [Fact]
    public async Task LoadAsync_RejectsBlankId()
    {
        var loader = new SampleLoader(new FakeSource());
        await Assert.ThrowsAsync<ArgumentException>(() => loader.LoadAsync(" "));
    }
}
