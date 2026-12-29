use super::Workspace;
use crate::{i18n::workspace as text, ui::FolioMenuItem};
use gpui_kit::{assets::IconName, *};
use std::{path::PathBuf, sync::Arc};
use windows::{
    Win32::{
        Foundation::ERROR_CANCELLED,
        Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
            WICConvertBitmapSource,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IDataObject},
        UI::{
            Shell::{
                ASSOC_FILTER_RECOMMENDED, BHID_DataObject, IAssocHandler, IShellItem, OAIF_EXEC,
                OPENASINFO, SHAssocEnumHandlers, SHCreateItemFromParsingName, SHDefExtractIconW,
                SHOpenWithDialog,
            },
            WindowsAndMessaging::{GetForegroundWindow, HICON},
        },
    },
    core::{HSTRING, Owned, PCWSTR, PWSTR, Result},
};

// GPUI initializes OLE on the window thread. Keep handlers on that thread until activation.
pub(super) fn submenu(app: Entity<Workspace>, path: PathBuf) -> FolioMenuItem {
    FolioMenuItem::submenu(text::MENU_OPEN_WITH_OTHER_APP.get(), move |mut sub| {
        sub = sub.min_w(px(212.));
        let file = HSTRING::from(path.as_os_str());
        if let Some(ext) = path.extension().filter(|ext| !ext.is_empty()) {
            let extension = HSTRING::from(format!(".{}", ext.to_string_lossy()));
            match recommended(&extension) {
                Ok(handlers) => {
                    for (name, handler) in handlers {
                        let app = app.clone();
                        let file = file.clone();
                        let item = FolioMenuItem::new(name);
                        let item = match handler_icon(&handler) {
                            Ok(icon) => {
                                item.custom_icon(move |_, _| img(icon.clone()).size(px(16.)))
                            }
                            Err(_) => item.icon(IconName::LayoutGrid),
                        };
                        sub = sub.item(item.on_click(move |_, _, cx| {
                            let result = unsafe {
                                SHCreateItemFromParsingName::<_, _, IShellItem>(&file, None)
                                    .and_then(|item| {
                                        item.BindToHandler::<_, IDataObject>(None, &BHID_DataObject)
                                    })
                                    .and_then(|data| handler.Invoke(&data))
                            };
                            if let Err(error) = result {
                                app.update(cx, |app, cx| app.report(error, cx));
                            }
                        }));
                    }
                }
                Err(error) => eprintln!("SHAssocEnumHandlers({extension}): {error}"),
            }
        }
        sub.separator().item(
            FolioMenuItem::new(text::MENU_CHOOSE_OTHER_APP.get())
                .icon(IconName::LayoutGrid)
                .on_click(move |_, _, cx| {
                    let info = OPENASINFO {
                        pcszFile: PCWSTR(file.as_ptr()),
                        pcszClass: PCWSTR::null(),
                        oaifInFlags: OAIF_EXEC,
                    };
                    if let Err(error) =
                        unsafe { SHOpenWithDialog(Some(GetForegroundWindow()), &info) }
                        && error.code() != ERROR_CANCELLED.to_hresult()
                    {
                        app.update(cx, |app, cx| app.report(error, cx));
                    }
                }),
        )
    })
    .icon(IconName::LayoutGrid)
}

fn recommended(extension: &HSTRING) -> Result<Vec<(String, IAssocHandler)>> {
    let handlers = unsafe { SHAssocEnumHandlers(extension, ASSOC_FILTER_RECOMMENDED)? };
    let mut apps = Vec::new();
    loop {
        let mut next = [None];
        let mut fetched = 0;
        unsafe { handlers.Next(&mut next, Some(&mut fetched))? };
        let [Some(handler)] = next else { break };
        let Ok(name) = (unsafe { handler.GetUIName() }) else {
            continue;
        };
        let label = unsafe { name.to_string() };
        unsafe { CoTaskMemFree(Some(name.0.cast())) };
        if let Ok(label) = label
            && !label.is_empty()
            && !apps.iter().any(|(other, _)| other == &label)
        {
            apps.push((label, handler));
        }
    }
    Ok(apps)
}

fn handler_icon(handler: &IAssocHandler) -> Result<Arc<RenderImage>> {
    unsafe {
        let mut path = PWSTR::null();
        let mut index = 0;
        handler.GetIconLocation(&mut path, &mut index)?;
        let mut icon = HICON::default();
        let status = SHDefExtractIconW(PCWSTR(path.0), index, 0, Some(&mut icon), None, 32);
        CoTaskMemFree(Some(path.0.cast()));
        status.ok()?;
        let icon = Owned::new(icon);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let bitmap = factory.CreateBitmapFromHICON(*icon)?;
        let source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &bitmap)?;
        let (mut width, mut height) = (0, 0);
        source.GetSize(&mut width, &mut height)?;
        let mut pixels = image::RgbaImage::new(width, height);
        source.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        Ok(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
    }
}
