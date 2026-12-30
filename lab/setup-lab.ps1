<#
Builds a test server for iisbuster. Run it as Administrator INSIDE a throw-away Windows Server VM,
with the Windows installation disc inserted (it holds the .NET 3.5 files).
All sites and names are invented. Never run this on a real server.
#>
$ErrorActionPreference = 'Stop'
if ((Get-CimInstance Win32_ComputerSystem).Model -notmatch 'VirtualBox|VMware|Virtual Machine|KVM|QEMU|HVM') { throw 'This is not a virtual machine, stopping.' }

$sxs = Get-PSDrive -PSProvider FileSystem | ForEach-Object { Join-Path $_.Root 'sources\sxs' } | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($sxs) { Install-WindowsFeature NET-Framework-Core -Source $sxs | Out-Null }
Install-WindowsFeature Web-Server, Web-Asp-Net45, Web-Scripting-Tools | Out-Null
if ($sxs) { Install-WindowsFeature Web-Asp-Net | Out-Null }
Import-Module WebAdministration
$root = 'C:\inetpub\wwwroot'

function Add-Site($name, $title, $folders, $files) {
    New-Item -ItemType Directory -Force "$root\$name" | Out-Null
    foreach ($f in $folders) { New-Item -ItemType Directory -Force "$root\$name\$f" | Out-Null }
    foreach ($f in $files) { '<%@ Page Language="C#" %>x' | Set-Content -LiteralPath "$root\$name\$f" }
    "<html><title>$title</title><body>$title</body></html>" | Set-Content "$root\$name\default.htm"
}

# Eight sites from different fields and languages
Add-Site 'hospital' 'City Hospital - appointments, patient records and laboratory' @('PatientRecords', 'billing_archive', 'LabResults2019') @('appointmentbooking.aspx', 'doctorschedule.aspx', 'radiologyimages.zip')
Add-Site 'uni' 'University student portal, exam results and library' @('StudentPortal', 'librarycatalogue', 'ExamPapers2024') @('courseregistration.aspx', 'timetableviewer.aspx', 'scholarship-form.pdf')
Add-Site 'bank' 'Online banking' @('internetbanking', 'loanapplication', 'transfers_v2') @('branchlocator.aspx', 'currencyconverter.aspx', 'monthlystatement.xlsx')
Add-Site 'shop' 'Willkommen im Kundenportal - Rechnungen und Bestellungen' @('kundenportal', 'rechnungen2020', 'bestellungen') @('mitarbeiterliste.aspx', 'warenkorb_alt.aspx', 'preisliste.xlsx')
Add-Site 'insure' 'Insurance claims and policy renewal' @('ClaimDocuments', 'policyrenewal', 'AgentPortal') @('claimstatus.aspx', 'premiumcalculator.aspx', 'brokerlist.xlsx')
Add-Site 'city' 'City council - permits, parking and property tax' @('BuildingPermits', 'propertytax_old', 'meetingminutes') @('parkingfines.aspx', 'newsletter2021.pdf', 'complaintform.aspx')
Add-Site 'usine' 'Bienvenue - espace client et catalogue produits' @('espaceclient', 'commandes2023', 'catalogueproduits') @('listeclients.aspx', 'facturation.asmx', 'tarifs_ancien.xlsx')
Add-Site 'soft' 'Software downloads and licence keys' @('downloadcenter', 'CustomerUploads', 'licensekeys_backup') @('ticketsystem.aspx', 'releasenotes.html', 'webhookhandler.ashx')

# Difficult names: hidden file types, numbered and hashed names, no short name at all, ~3 inside a long name
Add-Site 'special' 'Special cases' @('bin', 'admin', 'Customer Portal', 'goldmember_old', 'qx7zkkwplm', 'verylongfoldername') @('web.config.bak', 'database.mdb', 'settings.inc', 'plain.asp', 'abc.html',
    'Report Summary 1.txt', 'Report Summary 2.txt', 'Report Summary 3.txt', 'Report Summary 4.txt', 'Report Summary 5.txt', 'Report Summary 6.txt',
    'upload_smith~31337final_report.html', 'verylongfoldername.config', 'scripts.css.min.js')
'x' | Set-Content "$root\special\bin\CompanyPortal.dll"
'x' | Set-Content "$root\special\bin\Newtonsoft.Json.dll"
'<configuration></configuration>' | Set-Content "$root\special\web.config"
# Content below folders whose full name is hard to guess, and in folders that IIS protects
Add-Site 'special\qx7zkkwplm' 'Inner' @('quarterlyreports') @('customerinvoice.xlsx')
Add-Site 'special\qx7zkkwplm\quarterlyreports' 'Inner' @() @('budgetplanning.xlsx')
Add-Site 'special\App_Data' 'Data' @() @('customerdatabase.mdf', 'R&D notes+plans.txt')
Add-Site 'special\bin\roslyn' 'Compiler' @() @('Microsoft.CSharp.Core.targets')

# The same small application with ASP.NET 2.0 and 4
foreach ($a in @(@('app20', 'v2.0'), @('app40', 'v4.0'))) {
    if ($a[1] -eq 'v2.0' -and -not $sxs) { continue }
    Add-Site $a[0] 'Application' @('adminconsole', 'exportfiles') @('reportviewer.aspx')
    '<%@ Page Language="C#" %><html><a href="reportviewer.aspx">x</a><script src="scripts/customermenu.js"></script></html>' | Set-Content "$root\$($a[0])\default.aspx"
    if (-not (Test-Path "IIS:\AppPools\$($a[0])")) { New-WebAppPool $a[0] | Out-Null }
    Set-ItemProperty "IIS:\AppPools\$($a[0])" managedRuntimeVersion $a[1]
    New-WebApplication -Site 'Default Web Site' -Name $a[0] -PhysicalPath "$root\$($a[0])" -ApplicationPool $a[0] -Force | Out-Null
}

$c = New-SelfSignedCertificate -DnsName lab.local -CertStoreLocation Cert:\LocalMachine\My
if (-not (Get-WebBinding -Protocol https)) { New-WebBinding -Name 'Default Web Site' -Protocol https -Port 443 }
if (-not (Test-Path IIS:\SslBindings\0.0.0.0!443)) { $c | New-Item IIS:\SslBindings\0.0.0.0!443 | Out-Null }

# The answers, to compare with a scan
Get-ChildItem $root -Directory | ForEach-Object { cmd /c "dir /x `"$($_.FullName)`"" } | Where-Object { $_ -match '~\d' }
'LAB READY'
