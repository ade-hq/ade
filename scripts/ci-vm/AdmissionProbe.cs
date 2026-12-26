using System;
using System.IO;
using System.Reflection;
using System.Threading;
using System.Threading.Tasks;
using GitHub.DistributedTask.Pipelines;
using GitHub.DistributedTask.WebApi;
using GitHub.Runner.Common;

namespace GitHub.Runner.Worker
{
    // Supplies only the context used before workflow setup. The sentinel
    // intercepts the first setup output after the real admission hook.
    public class AdmissionProbe : DispatchProxy
    {
        private readonly GlobalContext global = new();
        private IExecutionContext context;
        private string eventName;
        private string repository;
        private string reference;
        private string payload;
        private TaskResult? result;
        private const string Sha = "1111111111111111111111111111111111111111";
        private const string Branch = "refs/heads/real/ci-linux-probe";
        private const string Repository = "ade-hq/ade";

        protected override object Invoke(MethodInfo method, object[] args)
        {
            switch (method.Name)
            {
                case "CreateChild": return context;
                case "get_Global": return global;
                case "get_StepTelemetry": return Activator.CreateInstance(method.ReturnType);
                case "get_CancellationToken": return CancellationToken.None;
                case "GetGitHubContext":
                    return (string)args[0] switch
                    {
                        "event_name" => eventName,
                        "repository" => repository,
                        "ref" => reference,
                        "sha" => Sha,
                        "event_path" => payload,
                        _ => throw new InvalidOperationException("Unexpected context lookup")
                    };
                case "Write":
                    if (((string)args[1]).StartsWith("Current runner version:", StringComparison.Ordinal))
                        throw new SetupSentinel();
                    return 0L;
                case "set_Result": result = (TaskResult?)args[0]; return null;
                case "Complete": return result ?? TaskResult.Succeeded;
                case "Start":
                case "WriteWebhookPayload":
                case "AddIssue": return null;
                default: throw new InvalidOperationException($"Unexpected setup operation: {method.Name}");
            }
        }

        private sealed class SetupSentinel : Exception { }

        private static string EventPayload(string repo, bool fork, string reference, string extra = "") =>
            $"{{\"repository\":{{\"full_name\":\"{repo}\",\"fork\":{fork.ToString().ToLowerInvariant()}}}," +
            $"\"ref\":\"{reference}\",\"after\":\"{Sha}\",\"deleted\":false{extra}}}";

        public static async Task<int> Run(IHostContext host)
        {
            const string fork = "example/ade";
            const string main = "refs/heads/main";
            const string full = "refs/heads/full/probe";
            var cases = new[]
            {
                ("own push", "push", Repository, Branch, EventPayload(Repository, false, Branch), true),
                ("same-repository pull request", "pull_request", Repository, Branch, EventPayload(Repository, false, Branch), false),
                ("fork push", "push", fork, Branch, EventPayload(fork, true, Branch), false),
                ("fork pull request", "pull_request", Repository, Branch, EventPayload(Repository, false, Branch, ",\"pull_request\":{\"head\":{\"repo\":{\"full_name\":\"example/ade\"}}}"), false),
                ("foreign push payload", "push", Repository, Branch, EventPayload(fork, true, Branch), false),
                ("main push", "push", Repository, main, EventPayload(Repository, false, main), false),
                ("full gate push", "push", Repository, full, EventPayload(Repository, false, full), false)
            };
            var file = Path.GetTempFileName();
            try
            {
                foreach (var (name, eventName, repo, reference, json, expected) in cases)
                {
                    File.WriteAllText(file, json);
                    var context = Create<IExecutionContext, AdmissionProbe>();
                    var probe = (AdmissionProbe)(object)context;
                    probe.context = context;
                    probe.eventName = eventName;
                    probe.repository = repo;
                    probe.reference = reference;
                    probe.payload = file;
                    var extension = new JobExtension();
                    extension.Initialize(host);
                    try
                    {
                        var message = (AgentJobRequestMessage)System.Runtime.CompilerServices.RuntimeHelpers.GetUninitializedObject(typeof(AgentJobRequestMessage));
                        await extension.InitializeJob(context, message);
                    }
                    catch (SetupSentinel) when (expected)
                    {
                        Console.WriteLine($"{name}: reached setup sentinel");
                        continue;
                    }
                    catch (InvalidOperationException error) when (!expected && error.Message == "Runner refused this job." && probe.result == TaskResult.Failed)
                    {
                        Console.WriteLine($"{name}: refused before setup sentinel");
                        continue;
                    }
                    Console.Error.WriteLine($"{name}: unexpected admission result");
                    return 1;
                }
                return 0;
            }
            finally
            {
                File.Delete(file);
            }
        }
    }
}
