param([string]$Exe=(Join-Path $PSScriptRoot '..\dist\HaiyuePet-M07.exe'),[ValidateSet('first','replay')][string]$ReleaseFixture)
$ErrorActionPreference='Stop'
. "$PSScriptRoot\test-windows.ps1"
function Wait-WorkshopOutput([string]$text){
    for($i=0;$i -lt 140;$i++){
        Start-Sleep -Milliseconds 75
        $value=[PetPractice]::Read($field,$app.Id)
        if($value.Contains($text)){return}
    }
    throw "Missing '$text', got $value"
}
function Confirm-Workshop([int]$button,[string]$title,[int]$decision){
    if($button){Send-PracticeClick $main $button}
    for($i=0;$i -lt 50;$i++){
        Start-Sleep -Milliseconds 50
        $popup=[PetPractice]::GetLastActivePopup($main)
        if($popup -ne $main -and [PetPractice]::Own($popup,$app.Id) -and [PetPractice]::Read($popup,$app.Id) -eq $title){
            Send-PracticeClick $popup $decision
            return
        }
    }
    throw "Missing test approval $title"
}
function Set-WorkshopFile([int]$button,[string]$title,[string]$file){
    Send-PracticeClick $main $button
    for($i=0;$i -lt 80;$i++){
        Start-Sleep -Milliseconds 75
        $popup=[PetPractice]::GetLastActivePopup($main)
        if($popup -eq $main -or ![PetPractice]::Own($popup,$app.Id) -or [PetPractice]::Read($popup,$app.Id) -ne $title){continue}
        $edit=[PetPractice]::FileEdit($popup,$app.Id)
        if(![PetPractice]::Own($edit,$app.Id)){continue}
        [void][PetPractice]::SendMessageW($edit,12,0,[Text.StringBuilder]::new($file))
        if([PetPractice]::Read($edit,$app.Id) -ne $file){throw 'Filename mismatch'}
        Send-PracticeClick $popup 1
        return
    }
    throw "Missing $title"
}
$profile=Join-Path $PSScriptRoot ("..\target\workshop-"+[Guid]::NewGuid().ToString('N'))
$stages='first','reuse','removed','demo','demo-again'
if($ReleaseFixture){
    $dir=Get-Item -LiteralPath $env:LOCALAPPDATA
    if($dir.FullName -notmatch '\\target\\release-qa-[a-f0-9]{32}\\profile$'){throw 'Expected a temporary release QA profile'}
    $stages=@($ReleaseFixture)
}else{
    $dir=New-Item -ItemType Directory -Path $profile
}
$info=[Diagnostics.ProcessStartInfo]::new((Resolve-Path -LiteralPath $Exe).Path,'--open-workshop')
$info.UseShellExecute=$false
$info.Environment['LOCALAPPDATA']=$dir.FullName
foreach($stage in $stages){
    if($stage -like 'demo*'){$info.Arguments='--workshop'}
    $app=[Diagnostics.Process]::Start($info)
    try{
        for($i=0;$i -lt 100;$i++){
            Start-Sleep -Milliseconds 80
            $app.Refresh()
            if($app.MainWindowTitle -eq '海月 · 工具工坊'){break}
        }
        $main=$app.MainWindowHandle
        if([PetPractice]::Read($main,$app.Id) -ne '海月 · 工具工坊'){throw "Workshop did not open: $($app.MainWindowTitle)"}
        $field=[PetPractice]::GetDlgItem($main,612)
        if($stage -eq 'first'){
            Wait-WorkshopOutput '离线生成'
            foreach($decision in 7,6){
                Confirm-Workshop 601 '在本机开发工具' 6
                Wait-WorkshopOutput 'image.dimensions-date'
                Send-PracticeClick $main 610
                Wait-WorkshopOutput '(module'
                Send-PracticeClick $main 611
                Wait-WorkshopOutput '7 条宿主用例'
                Confirm-Workshop 602 '批准本项目安装？' $decision
                if($decision -eq 7){Wait-WorkshopOutput '已拒绝安装'}
                else{Wait-WorkshopOutput '已安装'}
            }
        }elseif($stage -eq 'replay'){
            Wait-WorkshopOutput 'SHA-256'
            Send-PracticeClick $main 604
            Wait-WorkshopOutput '4 张已识别'
        }elseif($stage -eq 'reuse'){
            Wait-WorkshopOutput 'SHA-256'
            Send-PracticeClick $main 604
            Wait-WorkshopOutput '4 张已识别'
            $png=Join-Path $dir.FullName '2024-02-29.png'
            $txt=Join-Path $dir.FullName 'report.txt'
            [IO.File]::WriteAllBytes($png,[Convert]::FromBase64String('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='))
            $before=(Get-FileHash $png).Hash
            foreach($answer in 7,6){
                Set-WorkshopFile 605 '选择本次使用的 PNG 截图 · 最多 128 张' $png
                Confirm-Workshop 0 '仅本次读取 PNG 元数据' $answer
                if($answer -eq 7){Wait-WorkshopOutput '未授权'}else{Wait-WorkshopOutput '2024-02-29.png'}
            }
            Set-WorkshopFile 606 '新建清单 · 不能覆盖已有文件' $txt
            Wait-WorkshopOutput '已新建清单'
            if((Get-FileHash $png).Hash -ne $before -or !(Get-Content -Raw -Encoding utf8 $txt).Contains('1 × 1')){throw 'Invalid archive export'}
            'native picker decline=blocked allow=1x1 txt=verified original=unchanged'
            Confirm-Workshop 608 '管理归档工具' 6
            Wait-WorkshopOutput '离线生成'
        }elseif($stage -eq 'demo'){
            Wait-WorkshopOutput '离线生成'
            Confirm-Workshop 601 '在本机开发工具' 6
            Wait-WorkshopOutput 'image.dimensions-date'
            Confirm-Workshop 602 '批准本项目安装？' 6
            Wait-WorkshopOutput '已安装'
            Send-PracticeClick $main 604
            Wait-WorkshopOutput '4 张已识别'
        }elseif($stage -eq 'demo-again'){
            Wait-WorkshopOutput '离线生成'
            Send-PracticeClick $main 609
            Wait-WorkshopOutput '最近 20 条审批记录'
            if([PetPractice]::Read($field,$app.Id).Contains('批准安装')){throw 'Demo leaked into another session'}
        }else{
            Wait-WorkshopOutput '离线生成'
            Send-PracticeClick $main 609
            foreach($entry in '拒绝安装','批准安装','停用'){Wait-WorkshopOutput $entry}
        }
        [void][PetPractice]::PostMessageW($main,16,0,0)
        if(!$app.WaitForExit(5000) -or $app.ExitCode -ne 0){throw 'Workshop did not exit cleanly'}
        "native workshop $stage=ok"
    }finally{
        if(!$app.HasExited){$app.Kill()}
        $app.Dispose()
    }
}
if(!$ReleaseFixture){'PASS native workshop, decline, install, process restart, reuse, removal, audit'}
