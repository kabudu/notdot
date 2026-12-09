$ErrorActionPreference = 'Stop'
try {
    Import-Module (Join-Path $PSHOME 'Modules\NetSecurity\NetSecurity.psd1')
    if (-not [IO.File]::Exists($application)) { exit 1 }

    # Keep stable and beta installs independent. Program and local subnet
    # restrictions remain in force if the listener gets a new port.
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $hash = [BitConverter]::ToString($sha.ComputeHash(
            [Text.Encoding]::Unicode.GetBytes($application.ToUpperInvariant())
        )).Replace('-', '').Substring(0, 16)
    } finally {
        $sha.Dispose()
    }
    $name = "notdot-phones-$hash"
    $rule = @{
        Name = $name
        PolicyStore = 'PersistentStore'
        Direction = 'Inbound'
        Action = 'Allow'
        Enabled = 'True'
        Profile = 'Private'
        Program = $application
        Protocol = 'UDP'
        RemoteAddress = 'LocalSubnet'
        InterfaceType = @('Wireless', 'Wired')
        EdgeTraversalPolicy = 'Block'
    }

    if (Get-NetFirewallRule -Name $name -PolicyStore PersistentStore -ErrorAction SilentlyContinue) {
        Set-NetFirewallRule @rule
    } else {
        New-NetFirewallRule @rule -DisplayName "notdot phone connections ($hash)" | Out-Null
    }
    $active = Get-NetFirewallRule -Name $name -PolicyStore ActiveStore
    if ($active.Enabled -ne 'True' -or $active.Profile -ne 'Private' -or $active.Action -ne 'Allow') { exit 1 }
    exit 0
} catch {
    exit 1
}
