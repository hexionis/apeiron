// Backs up a folder into a new repository, then prints what is in it.
// Usage: dotnet run <new repository> <folder>

using Apeiron;

using var repo = Repository.Init(args[0]);
using var job = repo.Backup(new() { Source = args[1], Ref = "main" });
var done = await job.WaitAsync(new Progress<Progress>(p => Console.WriteLine($"{p.Phase} {p.ItemsDone}")));
Console.WriteLine($"snapshot {done.Snapshot}");

foreach (var entry in repo.List(new() { Snapshot = "main" }))
{
    Console.WriteLine($"{entry.Kind} {entry.Name}");
}
