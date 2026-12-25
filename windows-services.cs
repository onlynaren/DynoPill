using System;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Reflection;
using System.Threading;

public static class DynoPillWindowsServices
{
    public static int ConvertWord(string input)
    {
        var args = input.Split('|');
        if (args.Length != 3) return -1;
        int result = -1;
        var thread = new Thread(() => {
            try { ConvertOnSta(args[0], args[1], args[2]); result = 0; }
            catch (Exception error)
            {
                if (error is TargetInvocationException && error.InnerException != null) error = error.InnerException;
                result = error.HResult == 0 ? -1 : error.HResult;
            }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.IsBackground = true;
        thread.Start();
        thread.Join();
        return result;
    }

    static void ConvertOnSta(string mode, string input, string output)
    {
        object word = null, documents = null, document = null, content = null;
        try
        {
            word = Activator.CreateInstance(Type.GetTypeFromProgID("Word.Application", true));
            Set(word, "Visible", false);
            Set(word, "DisplayAlerts", 0);
            Set(word, "AutomationSecurity", 3);
            Set(word, "ScreenUpdating", false);
            documents = Get(word, "Documents");
            document = Call(documents, "Open", input, false, true, false);
            switch (mode)
            {
                case "pdf": Call(document, "ExportAsFixedFormat", output, 17); break;
                case "docx": Call(document, "SaveAs2", output, 16); break;
                case "md":
                    content = Get(document, "Content");
                    string text = (string)Get(content, "Text");
                    File.WriteAllText(output, string.Join(Environment.NewLine + Environment.NewLine,
                        text.Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries)
                            .Select(line => line.Replace("\a", "").Trim())
                            .Where(line => line.Length > 0)) + Environment.NewLine);
                    break;
                default: throw new ArgumentException("Unsupported Word conversion");
            }
        }
        finally
        {
            Release(content);
            Close(document, "Close");
            Release(documents);
            Close(word, "Quit");
        }
    }

    static object Get(object target, string name)
    {
        return target.GetType().InvokeMember(name, BindingFlags.GetProperty, null, target, null);
    }

    static void Set(object target, string name, object value)
    {
        target.GetType().InvokeMember(name, BindingFlags.SetProperty, null, target, new[] { value });
    }

    static object Call(object target, string name, params object[] args)
    {
        return target.GetType().InvokeMember(name, BindingFlags.InvokeMethod | BindingFlags.OptionalParamBinding,
            null, target, args);
    }

    static void Close(object target, string member)
    {
        if (target == null) return;
        try { Call(target, member, 0); }
        catch (COMException) { }
        catch (TargetInvocationException) { }
        finally { Release(target); }
    }

    static void Release(object value)
    {
        if (value != null && Marshal.IsComObject(value)) Marshal.ReleaseComObject(value);
    }
}
