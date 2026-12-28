using Spoke.LocalSignIn;

// One request per process. Every outcome is a line on stdout, so the exit code only tells whether that line was written.
try
{
    using var input = Console.OpenStandardInput();
    using var output = Console.OpenStandardOutput();
    await Helper.Run(input, output, new SignIn());
    return 0;
}
catch { return 1; }
