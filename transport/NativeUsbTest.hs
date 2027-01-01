{-# LANGUAGE ForeignFunctionInterface #-}
-- The native inventory through the real provider. fuji_usb_list keeps the
-- device list in process state, so the second call in a process is where a
-- one-call-per-process assumption would show; the synthetic tests substitute
-- the UsbApi record and never run the provider, so none of them can fail on
-- it. This test enumerates the host bus and, with no camera attached, opens,
-- claims and transfers nothing. It also calls the provider's size gate
-- directly, which touches no device.
module Main where

import Control.Exception (SomeException, displayException, try)
import Control.Monad (forM_, unless)
import Foreign.C.Types (CInt (..))
import FujiAF.Native (nativeApi, parseAdmittedUsb)
import FujiAF.Transport (Candidate, UsbApi (..))

foreign import ccall unsafe "fuji_usb_transfer_size_admitted" sizeAdmitted :: CInt -> CInt -> IO CInt

check :: String -> Bool -> IO ()
check label yes = unless yes (error label)

stage :: String -> IO () -> IO ()
stage label action = either (\e -> error (label++" failed: "++displayException e)) pure =<< (try action :: IO (Either SomeException ()))

-- A listing that returns has a usable inventory: the provider reads the path
-- and every descriptor field of every entry through the C accessors, so a
-- refusal, a short read or an unreadable field cannot survive it.
listOnce :: UsbApi -> IO (Either SomeException [Candidate])
listOnce api = try (usbList api 0)

inventoryOf :: String -> Either SomeException [Candidate] -> IO [Candidate]
inventoryOf label result = either (\e -> error (label++" native listing failed: "++displayException e)) pure result

main :: IO ()
main = do
  check "admitted USB generation and address parse" (case parseAdmittedUsb "217" "41296" "5" "12" of
    Just _ -> True
    Nothing -> False)
  forM_ [("0","41296","5","12"),("217","0","5","12"),("217","41296","0","12")
        ,("217","41296","5","0"),("217","41296","5","128"),("217","41296","256","12")
        ,("18446744073709551616","41296","5","12"),("217","41296","5","-1")
        ,("217","41296","5","12garbage")] $ \(device,inode,bus,address) ->
    check ("invalid admitted USB attachment: "++show (device,inode,bus,address))
      (case parseAdmittedUsb device inode bus address of Nothing -> True; Just _ -> False)
  -- Kinds: 0 control, 1 bulk OUT, 2 bulk IN.
  forM_ [ (2,1,True), (2,0x100000,True), (2,0x100001,False), (2,0,False)
        , (1,292,True), (1,293,False), (1,0x100000,False), (0,12,True), (0,293,False), (0,0x100000,False) ] $ \(kind,size,admitted) -> do
    result <- sizeAdmitted kind size
    check ("provider size gate for kind "++show kind++", "++show size++" bytes") ((result /= 0) == admitted)
  let api = nativeApi
  stage "native load and init" (usbInit api 0)
  first <- listOnce api
  second <- listOnce api
  third <- listOnce api
  stage "native exit" (usbExit api 0)
  firstInventory <- inventoryOf "first" first
  secondInventory <- inventoryOf "second" second
  thirdInventory <- inventoryOf "third" third
  check ("each listing returns the same inventory: "++show (map length [firstInventory,secondInventory,thirdInventory]))
    (firstInventory == secondInventory && secondInventory == thirdInventory)
  putStrLn ("native-usb: "++show (length firstInventory)++" host devices, listed three times with equal inventory")
