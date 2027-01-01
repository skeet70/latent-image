{-# LANGUAGE ForeignFunctionInterface #-}
module FujiAF.Native (nativeApi, admittedNativeApi, parseAdmittedUsb, AdmittedUsb, nativeApiWith, NativeCalls(..)) where

import Control.Concurrent (forkIO, rtsSupportsBoundThreads)
import Control.Concurrent.MVar
import Control.Exception (SomeException, throwIO, try)
import Control.Monad (forM, unless, when)
import Data.Char (isDigit)
import Foreign
import Foreign.C
import Text.Read (readMaybe)
import qualified GHC.Foreign as GHC
import GHC.IO.Encoding (utf8)
import System.Timeout (timeout)
import FujiAF.Transport
import qualified FujiAF.Broker as P

foreign import ccall safe "fuji_usb_load" loadUSB :: IO CInt
foreign import ccall safe "fuji_usb_init" initUSB :: IO CInt
foreign import ccall safe "fuji_usb_bind_admitted" bindAdmittedUSB :: CULLong -> CULLong -> CUInt -> CUInt -> IO CInt
foreign import ccall safe "fuji_usb_list" listUSB :: IO CInt
foreign import ccall unsafe "fuji_usb_path" pathUSB :: CInt -> IO CString
foreign import ccall unsafe "fuji_usb_field" fieldUSB :: CInt -> CInt -> IO CInt
foreign import ccall safe "fuji_usb_open" openUSB :: CString -> IO CInt
foreign import ccall safe "fuji_usb_claim" claimUSB :: IO CInt
foreign import ccall safe "fuji_usb_transfer" transferUSB :: CInt -> CInt -> Ptr Word8 -> CInt -> CUInt -> Ptr CInt -> IO CInt
foreign import ccall safe "fuji_usb_release" releaseUSB :: IO CInt
foreign import ccall safe "fuji_usb_close" closeUSB :: IO CInt
foreign import ccall safe "fuji_usb_exit" exitUSB :: IO CInt
foreign import ccall safe "fuji_usb_trace" traceUSB :: Ptr Word8 -> CInt -> IO CInt

data AdmittedUsb = AdmittedUsb CULLong CULLong CUInt CUInt

parseAdmittedUsb :: String -> String -> String -> String -> Maybe AdmittedUsb
parseAdmittedUsb device inode bus address = do
  sysfsDevice <- decimal device
  sysfsInode <- decimal inode
  usbBus <- decimal bus
  usbAddress <- decimal address
  if sysfsDevice > 0 && sysfsDevice <= toInteger (maxBound :: CULLong)
    && sysfsInode > 0 && sysfsInode <= toInteger (maxBound :: CULLong)
    && usbBus >= 1 && usbBus <= 255
    && usbAddress >= 1 && usbAddress <= 127
    then Just (AdmittedUsb (fromInteger sysfsDevice) (fromInteger sysfsInode)
      (fromInteger usbBus) (fromInteger usbAddress))
    else Nothing
  where
    decimal digits
      | not (null digits) && length digits <= 20 && all isDigit digits = readMaybe digits
      | otherwise = Nothing

-- The transport/usb provider's entry points this module marshals through.
data NativeCalls = NativeCalls
  { callLoad :: IO CInt, callInit :: IO CInt, callList :: IO CInt
  , callPath :: CInt -> IO CString, callField :: CInt -> CInt -> IO CInt
  , callOpen :: CString -> IO CInt, callClaim :: IO CInt
  , callTransfer :: CInt -> CInt -> Ptr Word8 -> CInt -> CUInt -> Ptr CInt -> IO CInt
  , callRelease :: IO CInt, callClose :: IO CInt, callExit :: IO CInt
  , callTrace :: Ptr Word8 -> CInt -> IO CInt
  }

-- The provider's UTF-8 trace of its latest transfer, at most providerTraceBytes.
providerTrace :: NativeCalls -> IO String
providerTrace calls = allocaBytes providerTraceBytes $ \buffer -> do
  size <- callTrace calls buffer (fromIntegral providerTraceBytes)
  GHC.peekCStringLen utf8 (castPtr buffer, max 0 (min providerTraceBytes (fromIntegral size)))

-- Runs one provider call given ms milliseconds on its own thread and waits for
-- it at most ms plus providerReturnGraceMs of real time; a call still running
-- then is left on its thread and reported as ProviderUnreturned. A blocked
-- safe foreign call leaves the waiting thread running only under the threaded
-- RTS, which nativeApi requires.
within :: Int -> IO a -> IO a
within ms call = do
  result <- newEmptyMVar
  _ <- forkIO (try call >>= putMVar result)
  let waitedMs = ms + providerReturnGraceMs
  returned <- timeout (waitedMs*1000) (takeMVar result)
  case returned of
    Just (Left e) -> throwIO (e :: SomeException)
    Just (Right value) -> pure value
    Nothing -> throwIO (ProviderUnreturned waitedMs)

status :: String -> IO CInt -> IO ()
status label action = do
  result <- action
  unless (result == 0) (P.reject (label++" native status "++show result))

-- Constructing this record is inert. Only usbInit touches the provider, and it
-- refuses before loading it unless the RTS is threaded: a provider call blocks
-- its OS thread, and only the threaded RTS keeps `within`'s wait running
-- meanwhile.
nativeApi :: UsbApi
nativeApi = api { usbInit = \ms -> do
    unless rtsSupportsBoundThreads (P.reject "the native provider needs the threaded RTS; no provider call made")
    usbInit api ms }
  where api = nativeApiWith (NativeCalls loadUSB initUSB listUSB pathUSB fieldUSB openUSB claimUSB transferUSB releaseUSB closeUSB exitUSB traceUSB)

admittedNativeApi :: AdmittedUsb -> UsbApi
admittedNativeApi (AdmittedUsb device inode bus address) = nativeApi
  { usbInit = \ms -> do
      usbInit nativeApi ms
      within ms (status "bind admitted USB" (bindAdmittedUSB device inode bus address))
  }

nativeApiWith :: NativeCalls -> UsbApi
nativeApiWith calls = UsbApi
  { usbInit = \ms -> within ms $ do
      status "load" (callLoad calls)
      status "init" (callInit calls)
  , usbList = \ms -> within ms $ do
      count <- callList calls
      when (count < 0 || count > 64) (P.reject ("native inventory status "++show count))
      forM [0..count-1] $ \i -> do
        path <- callPath calls i >>= peekCString
        values <- forM ([0..11]++[37,38]) (fmap fromIntegral . callField calls i)
        extraCount <- fromIntegral <$> callField calls i 12
        when (extraCount < 0 || extraCount > (6::Int)) (P.reject "extra endpoint cap")
        extras <- forM [0..extraCount-1] $ \j -> do
          fields <- forM [13+j*4..16+j*4] (fmap fromIntegral . callField calls i . fromIntegral)
          case fields of [a,b,c,d] -> pure (a,b,c,d); _ -> P.reject "native endpoint shape"
        case values of
          [vendor,productId,config,iface,alt,cls,sub,proto,ein,eout,pin,pout,iin,iout] -> pure (Candidate path vendor productId (Descriptors config iface alt cls sub proto ein eout pin pout iin iout extras))
          _ -> P.reject "native descriptor shape"
  , usbOpen = \device ms -> within ms (status "open" (withCString (physicalPath device) (callOpen calls)))
  , usbClaim = \iface ms -> unless (iface==0) (P.reject "interface not allowed") >> within ms (status "claim" (callClaim calls))
  , usbTransfer = \packet milliseconds -> within milliseconds $ do
      (kind,endpoint,input,size) <- case packet of
        P.ControlWrite 0x43 0 0 0 bytes -> pure (0::CInt,0,Just bytes,length bytes)
        P.BulkOut ep bytes -> pure (1,ep,Just bytes,length bytes)
        P.BulkIn ep n -> pure (2,ep,Nothing,n)
        _ -> P.reject "unsupported native transfer"
      let withBuffer = maybe (allocaArray size) withArray input
      withBuffer $ \buffer -> alloca $ \countPtr -> do
        poke countPtr 0
        result <- callTransfer calls kind (fromIntegral endpoint) buffer (fromIntegral size) (fromIntegral milliseconds) countPtr
        count <- fromIntegral <$> peek countPtr
        let validCount = count >= 0 && count <= size
        bytes <- if kind==2 && validCount then peekArray count buffer else pure []
        unless (validCount && result == 0) $ do
          trace <- providerTrace calls
          throwIO (ProviderFailure (fromIntegral result) count bytes trace)
        pure (count,bytes)
  , usbRelease = \iface ms -> unless (iface==0) (P.reject "interface not allowed") >> within ms (status "release" (callRelease calls))
  , usbClose = \ms -> within ms (status "close" (callClose calls))
  , usbExit = \ms -> within ms (status "exit" (callExit calls))
  }
