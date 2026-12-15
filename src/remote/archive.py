"""Server-side archive command. The SSH client supplies one JSON request on stdin."""
import ctypes
import gzip
import json
import os
import shutil
import stat
import sys
import tarfile
import tempfile
import zipfile


def publish(source, destination):
    # Atomic no-replace for both files and directories. Never fall back to os.rename.
    libc = ctypes.CDLL(None, use_errno=True)
    src, dst = os.fsencode(source), os.fsencode(destination)
    if sys.platform == "darwin":
        result = libc.renamex_np(src, dst, 4)  # RENAME_EXCL
    elif sys.platform.startswith("linux") and hasattr(libc, "renameat2"):
        result = libc.renameat2(-100, src, -100, dst, 1)  # AT_FDCWD, RENAME_NOREPLACE
    else:
        raise RuntimeError("Server lacks exclusive rename support")
    if result:
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), destination)


def pack(archive, names, zipped):
    def add(parent, name, path):
        if path.count("/") >= 128:
            raise ValueError("Folder nesting exceeds 128 levels")
        fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
        try:
            info = os.fstat(fd)
            directory = stat.S_ISDIR(info.st_mode)
            if not directory and not stat.S_ISREG(info.st_mode):
                raise ValueError("Cannot compress a link or special file")
            if zipped:
                if directory:
                    archive.writestr(path + "/", b"")
                else:
                    with os.fdopen(fd, "rb", closefd=False) as src, archive.open(
                        path, "w", force_zip64=info.st_size >= 2**31
                    ) as dst:
                        shutil.copyfileobj(src, dst)
            else:
                member = tarfile.TarInfo(path)
                member.mode = info.st_mode & 0o777
                member.mtime = int(info.st_mtime)
                if directory:
                    member.type = tarfile.DIRTYPE
                    archive.addfile(member)
                else:
                    member.size = info.st_size
                    with os.fdopen(fd, "rb", closefd=False) as src:
                        archive.addfile(member, src)
            if directory:
                for child in os.listdir(fd):
                    add(fd, child, path + "/" + child)
            after = os.fstat(fd)
            if (info.st_size, info.st_mtime_ns) != (after.st_size, after.st_mtime_ns):
                raise ValueError("Source changed during compression")
        finally:
            os.close(fd)

    for name in names:
        add(None, name, name)


def unpack(archive, root, zipped):
    os.mkdir(root, 0o700)
    remaining = 64 << 30
    for index, member in enumerate(archive.infolist() if zipped else archive):
        if zipped:
            name, size, directory = member.filename, member.file_size, member.is_dir()
            if stat.S_IFMT(member.external_attr >> 16) not in (0, stat.S_IFDIR, stat.S_IFREG):
                raise ValueError("Archive contains a link or special file")
        else:
            name, size, directory = member.name, member.size, member.isdir()
            if not directory and not member.isfile():
                raise ValueError("Archive contains a link or special file")
        if not name or name.startswith("/") or ".." in name.split("/"):
            raise ValueError("Unsafe archive path")
        if index >= 100000 or size < 0 or size > remaining:
            raise ValueError("Archive exceeds 100,000 entries or 64 GiB")
        remaining -= size
        path = os.path.join(root, name)
        os.makedirs(path if directory else os.path.dirname(path), exist_ok=True)
        if not directory:
            with (archive.open(member) if zipped else archive.extractfile(member)) as src, open(path, "xb") as dst:
                shutil.copyfileobj(src, dst)
                if dst.tell() != size:
                    raise ValueError("Archive entry size mismatch")


def run(request):
    os.umask(0o077)
    os.chdir(bytes(request["folder"]))
    names = [os.fsdecode(bytes(name)) for name in request["names"]]
    destination = os.fsdecode(bytes(request["destination"]))
    if os.path.lexists(destination):
        raise FileExistsError("Destination already exists")
    fmt = request["format"]
    zipped = fmt in ("zip", "stored_zip")
    password = request["password"]
    extract = request["extract"]
    with tempfile.TemporaryDirectory(dir=".", prefix=".electro-goose-archive-") as stage:
        output = os.path.join(stage, "item")
        if extract:
            fd = os.open(names[0], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
            if not stat.S_ISREG(os.fstat(fd).st_mode):
                os.close(fd)
                raise ValueError("Expected a regular archive file")
            stream = os.fdopen(fd, "rb")
        else:
            stream = open(output, "xb")
        with stream:
            if zipped:
                cls = zipfile.ZipFile
                if password:
                    try:
                        import pyzipper
                    except ImportError:
                        raise RuntimeError("Password-protected ZIP requires pyzipper on the server")
                    cls = pyzipper.AESZipFile
                method = zipfile.ZIP_DEFLATED if fmt == "zip" else zipfile.ZIP_STORED
                with cls(stream, "r" if extract else "w", compression=method) as archive:
                    if password:
                        archive.setpassword(password.encode())
                        if not extract:
                            archive.setencryption(pyzipper.WZ_AES, nbits=256)
                    if extract:
                        unpack(archive, output, True)
                    else:
                        pack(archive, names, True)
            else:
                if fmt == "tar_gz":
                    stream = gzip.GzipFile(fileobj=stream, mode="rb" if extract else "wb")
                with stream:
                    with tarfile.open(fileobj=stream, mode="r:" if extract else "w") as archive:
                        if extract:
                            unpack(archive, output, False)
                        else:
                            pack(archive, names, False)
                    if extract:
                        padding = stream.read(1024 * 1024 + 1)
                        if len(padding) > 1024 * 1024 or padding.strip(b"\0"):
                            raise ValueError("Unexpected data after TAR archive")
        publish(output, destination)


try:
    run(json.load(sys.stdin))
    print("EG_ARCHIVE_OK")
except Exception as error:
    sys.exit(str(error))
