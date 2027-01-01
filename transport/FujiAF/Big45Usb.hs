{-# LANGUAGE OverloadedStrings #-}
module FujiAF.Big45Usb (withRemovalWatch, bootNanoseconds) where

import Control.Concurrent (threadWaitRead)
import Control.Exception (bracket)
import qualified Data.ByteString.Char8 as B
import Foreign.C.Error (throwErrnoIfMinus1, throwErrnoIfMinus1RetryMayBlock)
import Foreign.C.Types (CChar, CInt(..))
import Data.Word (Word64)
import Foreign.Marshal.Alloc (alloca, allocaBytes)
import Foreign.Ptr (Ptr, castPtr)
import Foreign.Storable (peek)
import System.Posix.IO (closeFd)
import System.Posix.Types (Fd(..))

foreign import ccall unsafe "big45_boot_nanoseconds" readBootTime :: Ptr Word64 -> IO CInt

bootNanoseconds :: IO Word64
bootNanoseconds = alloca $ \nanos -> do
  _ <- throwErrnoIfMinus1 "reading BIG45 suspend-inclusive clock" (readBootTime nanos)
  peek nanos

foreign import ccall unsafe "big45_usb_open" openWatch :: IO CInt
foreign import ccall unsafe "big45_usb_receive" receive :: CInt -> Ptr CChar -> CInt -> IO CInt

withRemovalWatch :: FilePath -> (IO () -> IO a) -> IO a
withRemovalWatch port use = bracket open close $ \fd -> use (watch fd)
  where
    open = throwErrnoIfMinus1 "opening BIG45 USB event socket" openWatch
    close = closeFd . Fd
    watch fd = allocaBytes capacity $ \buffer -> do
      let loop = do
            count <- throwErrnoIfMinus1RetryMayBlock "receiving BIG45 USB event"
              (receive fd (castPtr buffer) (fromIntegral capacity)) (threadWaitRead (fromIntegral fd))
            fields <- B.split '\0' <$> B.packCStringLen (castPtr buffer, fromIntegral count)
            if isRemoval fields then pure () else loop
      loop
    capacity = 16384
    isRemoval fields = all (`elem` fields) ["SUBSYSTEM=usb", "DEVTYPE=usb_device", "ACTION=remove"]
      && any (\field -> "DEVPATH=" `B.isPrefixOf` field && B.isSuffixOf (B.pack ('/' : port)) field) fields
