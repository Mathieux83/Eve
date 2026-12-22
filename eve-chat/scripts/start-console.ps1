$dir = 'C:\Users\Public\eve-chat\v2'
Get-Process eve-console -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300
Start-Process -FilePath "$dir\eve-console.exe" -WorkingDirectory $dir -WindowStyle Hidden -RedirectStandardOutput "$dir\console.log" -RedirectStandardError "$dir\console.err.log"
